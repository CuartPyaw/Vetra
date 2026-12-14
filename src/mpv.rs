//! Dynamic `libmpv.so.2` bindings, main playback session (`Player`), and the
//! event-driven background frame `Decoder` (with preview-over-thumbnail
//! priority preemption).

use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    fs,
    path::Path,
    ptr,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

use image::RgbaImage;

const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_END_FILE: c_int = 7;
const MPV_EVENT_FILE_LOADED: c_int = 8;
const MPV_EVENT_SEEK: c_int = 20;
const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;
const MPV_END_FILE_REASON_EOF: c_int = 0;
const MPV_END_FILE_REASON_ERROR: c_int = 4;

const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;
const MPV_RENDER_UPDATE_FRAME: u64 = 1;

#[repr(C)]
struct MpvRenderParam {
    kind: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MpvEndFileEvent {
    reason: c_int,
    error: c_int,
}

type WakeupCallback = unsafe extern "C" fn(*mut c_void);

#[derive(Clone, Copy)]
struct MpvApi {
    create: unsafe extern "C" fn() -> *mut c_void,
    initialize: unsafe extern "C" fn(*mut c_void) -> c_int,
    set_option_string: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
    set_property_string: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
    get_property: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int,
    get_property_string: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char,
    command: unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int,
    wait_event: unsafe extern "C" fn(*mut c_void, f64) -> *mut MpvEvent,
    free: unsafe extern "C" fn(*mut c_void),
    terminate_destroy: unsafe extern "C" fn(*mut c_void),
    error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    render_context_create:
        unsafe extern "C" fn(*mut *mut c_void, *mut c_void, *mut MpvRenderParam) -> c_int,
    render_context_update: unsafe extern "C" fn(*mut c_void) -> u64,
    render_context_render: unsafe extern "C" fn(*mut c_void, *mut MpvRenderParam) -> c_int,
    render_context_free: unsafe extern "C" fn(*mut c_void),
    set_wakeup_callback: unsafe extern "C" fn(*mut c_void, Option<WakeupCallback>, *mut c_void),
    render_set_update_callback:
        unsafe extern "C" fn(*mut c_void, Option<WakeupCallback>, *mut c_void),
}

// Function pointers resolved from `libmpv.so.2` remain valid for process life.
unsafe impl Send for MpvApi {}
unsafe impl Sync for MpvApi {}

fn load_api() -> Result<&'static MpvApi, String> {
    static API: OnceLock<Result<MpvApi, String>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let handle = libc::dlopen(
            c"libmpv.so.2".as_ptr(),
            libc::RTLD_NOW | libc::RTLD_LOCAL,
        );
        if handle.is_null() {
            let detail = CStr::from_ptr(libc::dlerror()).to_string_lossy();
            return Err(format!("无法加载 libmpv.so.2，请安装 mpv：{detail}"));
        }

        macro_rules! sym {
            ($name:literal) => {{
                let cname = concat!($name, "\0");
                let ptr = libc::dlsym(handle, cname.as_ptr().cast::<c_char>());
                if ptr.is_null() {
                    return Err(format!("libmpv 缺少符号 {}", $name));
                }
                #[allow(clippy::missing_transmute_annotations)]
                std::mem::transmute(ptr)
            }};
        }

        Ok(MpvApi {
            create: sym!("mpv_create"),
            initialize: sym!("mpv_initialize"),
            set_option_string: sym!("mpv_set_option_string"),
            set_property_string: sym!("mpv_set_property_string"),
            get_property: sym!("mpv_get_property"),
            get_property_string: sym!("mpv_get_property_string"),
            command: sym!("mpv_command"),
            wait_event: sym!("mpv_wait_event"),
            free: sym!("mpv_free"),
            terminate_destroy: sym!("mpv_terminate_destroy"),
            error_string: sym!("mpv_error_string"),
            render_context_create: sym!("mpv_render_context_create"),
            render_context_update: sym!("mpv_render_context_update"),
            render_context_render: sym!("mpv_render_context_render"),
            render_context_free: sym!("mpv_render_context_free"),
            set_wakeup_callback: sym!("mpv_set_wakeup_callback"),
            render_set_update_callback: sym!("mpv_render_context_set_update_callback"),
        })
    })
    .as_ref()
    .map_err(Clone::clone)
}

impl MpvApi {
    fn check(&self, code: c_int) -> Result<(), String> {
        if code < 0 {
            let msg = unsafe {
                let ptr = (self.error_string)(code);
                if ptr.is_null() {
                    "unknown mpv error".to_owned()
                } else {
                    CStr::from_ptr(ptr).to_string_lossy().into_owned()
                }
            };
            Err(msg)
        } else {
            Ok(())
        }
    }
}

fn ensure_c_numeric_locale() {
    // libmpv refuses to initialize when GTK sets LC_NUMERIC to a comma-decimal locale.
    unsafe {
        libc::setlocale(libc::LC_NUMERIC, c"C".as_ptr());
    }
}

pub fn validate_local_file(path: &str) -> Result<String, String> {
    if path.contains('\0') {
        return Err("文件路径包含空字符".into());
    }
    if path.contains("://") {
        return Err("仅支持本地视频文件".into());
    }
    let abs = std::path::absolute(Path::new(path)).map_err(|e| e.to_string())?;
    let meta = fs::metadata(&abs).map_err(|e| format!("{}: {e}", abs.display()))?;
    if !meta.is_file() {
        return Err("请选择本地常规文件".into());
    }
    Ok(abs.to_string_lossy().into_owned())
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Track {
    pub id: i32,
    pub kind: String,
    pub title: String,
    pub language: String,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub position: f64,
    pub duration: f64,
    pub volume: f64,
    pub speed: f64,
    pub width: i32,
    pub height: i32,
    pub paused: bool,
    pub muted: bool,
    pub ended: bool,
    pub loaded: bool,
    pub seeking: bool,
    pub title: String,
    pub codec: String,
    pub tracks: Vec<Track>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            position: 0.0,
            duration: 0.0,
            volume: 80.0,
            speed: 1.0,
            width: 0,
            height: 0,
            paused: false,
            muted: false,
            ended: false,
            loaded: false,
            seeking: false,
            title: String::new(),
            codec: String::new(),
            tracks: Vec::new(),
        }
    }
}

/// Shared RGBX (`rgb0`) frame buffer suitable for zero-copy GTK texture upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedFrame {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub bytes: Arc<Vec<u8>>,
}

const THUMBNAIL_PRIMARY_START: &str = "start=10%";
const THUMBNAIL_PRIMARY_FRAC: f64 = 0.10;
const THUMBNAIL_FALLBACK_FRACS: [f64; 4] = [0.20, 0.35, 0.50, 0.05];

#[derive(Clone, Copy, Debug)]
struct ThumbnailMetrics {
    luma_std: f32,
    dark_ratio: f32,
    bright_ratio: f32,
}

impl ThumbnailMetrics {
    fn is_informative(self) -> bool {
        self.luma_std >= 18.0 && self.dark_ratio <= 0.85 && self.bright_ratio <= 0.85
    }

    fn score(self) -> f32 {
        let usable = (1.0 - self.dark_ratio - self.bright_ratio).clamp(0.0, 1.0);
        self.luma_std * (0.1 + 0.9 * usable) + usable * 10.0
    }
}

impl SharedFrame {
    pub fn to_rgba_image(&self) -> RgbaImage {
        rgbx_to_rgba_image(self.bytes.as_slice(), self.width, self.height, self.stride)
    }

    fn thumbnail_metrics(&self) -> ThumbnailMetrics {
        let width = self.width as usize;
        let height = self.height as usize;
        if width == 0 || height == 0 {
            return ThumbnailMetrics {
                luma_std: 0.0,
                dark_ratio: 1.0,
                bright_ratio: 0.0,
            };
        }
        let step = 4usize;
        let bytes = self.bytes.as_slice();
        let mut count = 0.0_f64;
        let mut sum = 0.0_f64;
        let mut sum_sq = 0.0_f64;
        let mut dark = 0.0_f64;
        let mut bright = 0.0_f64;

        for y in (0..height).step_by(step) {
            let row = y * self.stride;
            for x in (0..width).step_by(step) {
                let idx = row + x * 4;
                if idx + 2 >= bytes.len() {
                    break;
                }
                let y_val = 0.299 * f64::from(bytes[idx])
                    + 0.587 * f64::from(bytes[idx + 1])
                    + 0.114 * f64::from(bytes[idx + 2]);
                sum += y_val;
                sum_sq += y_val * y_val;
                if y_val < 18.0 {
                    dark += 1.0;
                } else if y_val > 240.0 {
                    bright += 1.0;
                }
                count += 1.0;
            }
        }

        if count == 0.0 {
            return ThumbnailMetrics {
                luma_std: 0.0,
                dark_ratio: 1.0,
                bright_ratio: 0.0,
            };
        }

        let mean = sum / count;
        let variance = (sum_sq / count - mean * mean).max(0.0);
        ThumbnailMetrics {
            luma_std: variance.sqrt() as f32,
            dark_ratio: (dark / count) as f32,
            bright_ratio: (bright / count) as f32,
        }
    }
}

/// Decoded preview or presampled frame paired with its actual player timestamp.
#[derive(Clone, Debug)]
pub struct PreviewFrame {
    pub frame: SharedFrame,
    pub actual_second: f64,
}

fn rgbx_to_rgba_image(src: &[u8], width: u32, height: u32, stride: usize) -> RgbaImage {
    let mut out = vec![0_u8; (width * height * 4) as usize];
    let row_bytes = width as usize * 4;
    for y in 0..height as usize {
        let src_row = &src[y * stride..y * stride + row_bytes];
        let dst_row = &mut out[y * row_bytes..(y + 1) * row_bytes];
        dst_row.copy_from_slice(src_row);
        for px in dst_row.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
    }
    RgbaImage::from_raw(width, height, out).expect("valid dimensions")
}

/// 64-byte aligned RGBX (`rgb0`) frame buffer reused across renders.
pub struct FrameBuffer {
    storage: Vec<u8>,
    offset: usize,
    pub width: u32,
    pub height: u32,
    pub stride: usize,
}

impl FrameBuffer {
    fn new(width: u32, height: u32) -> Self {
        let stride = ((width as usize * 4) + 63) & !63;
        let mut storage = vec![0_u8; stride * height as usize + 63];
        let addr = storage.as_mut_ptr() as usize;
        let offset = (64 - (addr % 64)) % 64;
        Self {
            storage,
            offset,
            width,
            height,
            stride,
        }
    }

    pub fn bytes(&self) -> &[u8] {
        let len = self.stride * self.height as usize;
        &self.storage[self.offset..self.offset + len]
    }

    fn ptr_mut(&mut self) -> *mut u8 {
        unsafe { self.storage.as_mut_ptr().add(self.offset) }
    }

    pub fn to_shared_frame(&self) -> SharedFrame {
        SharedFrame {
            seq: 0,
            width: self.width,
            height: self.height,
            stride: self.stride,
            bytes: Arc::new(self.bytes().to_vec()),
        }
    }

    pub fn to_rgba_image(&self) -> RgbaImage {
        rgbx_to_rgba_image(self.bytes(), self.width, self.height, self.stride)
    }
}

/// Owns a `mpv_render_context` and double-buffered software surfaces. Kept
/// separate from client property calls so `Decoder` can drive client commands
/// and software rendering on dedicated OS threads without shared mutable state.
pub struct SoftwareRenderer {
    api: &'static MpvApi,
    render: *mut c_void,
    buffers: [Option<FrameBuffer>; 2],
    active: usize,
    callback_box: Option<*mut Box<dyn Fn() + Send + Sync>>,
}

unsafe impl Send for SoftwareRenderer {}

unsafe extern "C" fn boxed_wakeup_thunk(ctx: *mut c_void) {
    if !ctx.is_null() {
        let cb = unsafe { &*(ctx.cast::<Box<dyn Fn() + Send + Sync>>()) };
        cb();
    }
}

impl SoftwareRenderer {
    fn new(api: &'static MpvApi, mpv_handle: *mut c_void) -> Result<Self, String> {
        let mut render: *mut c_void = ptr::null_mut();
        let sw = c"sw";
        let mut params = [
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_API_TYPE,
                data: sw.as_ptr().cast_mut().cast::<c_void>(),
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        let code =
            unsafe { (api.render_context_create)(&mut render, mpv_handle, params.as_mut_ptr()) };
        api.check(code)?;
        Ok(Self {
            api,
            render,
            buffers: [None, None],
            active: 0,
            callback_box: None,
        })
    }

    pub fn set_update_callback(&mut self, callback: impl Fn() + Send + Sync + 'static) {
        if self.render.is_null() {
            return;
        }
        self.clear_callback();
        let boxed: Box<Box<dyn Fn() + Send + Sync>> = Box::new(Box::new(callback));
        let raw = Box::into_raw(boxed);
        self.callback_box = Some(raw);
        unsafe {
            (self.api.render_set_update_callback)(
                self.render,
                Some(boxed_wakeup_thunk),
                raw.cast::<c_void>(),
            );
        }
    }

    fn clear_callback(&mut self) {
        if let Some(raw) = self.callback_box.take() {
            if !self.render.is_null() {
                unsafe {
                    (self.api.render_set_update_callback)(self.render, None, ptr::null_mut());
                }
            }
            unsafe {
                drop(Box::from_raw(raw));
            }
        }
    }

    pub fn render_frame(
        &mut self,
        width: u32,
        height: u32,
        force: bool,
    ) -> Result<Option<&FrameBuffer>, String> {
        if self.render.is_null() {
            return Ok(None);
        }
        let width = width.clamp(16, 1920);
        let height = height.clamp(16, 1080);
        let resize = self.buffers[self.active]
            .as_ref()
            .is_none_or(|b| b.width != width || b.height != height);
        let flags = unsafe { (self.api.render_context_update)(self.render) };
        if (flags & MPV_RENDER_UPDATE_FRAME == 0) && !resize && !force {
            return Ok(None);
        }

        self.active = 1 - self.active;
        if self.buffers[self.active]
            .as_ref()
            .is_none_or(|b| b.width != width || b.height != height)
        {
            self.buffers[self.active] = Some(FrameBuffer::new(width, height));
        }

        let buf = self.buffers[self.active].as_mut().expect("allocated");
        let mut size = [width as c_int, height as c_int];
        let format = c"rgb0";
        let mut stride = buf.stride;
        let pixels = buf.ptr_mut();
        let mut params = [
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_SW_SIZE,
                data: size.as_mut_ptr().cast::<c_void>(),
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_SW_FORMAT,
                data: format.as_ptr().cast_mut().cast::<c_void>(),
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_SW_STRIDE,
                data: (&raw mut stride).cast::<c_void>(),
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_SW_POINTER,
                data: pixels.cast::<c_void>(),
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        let code = unsafe { (self.api.render_context_render)(self.render, params.as_mut_ptr()) };
        self.api.check(code)?;
        Ok(self.buffers[self.active].as_ref())
    }

    pub fn close(&mut self) {
        self.clear_callback();
        if !self.render.is_null() {
            unsafe {
                (self.api.render_context_free)(self.render);
            }
            self.render = ptr::null_mut();
        }
    }
}

impl Drop for SoftwareRenderer {
    fn drop(&mut self) {
        self.close();
    }
}

struct PendingSeek {
    target: f64,
    started: Instant,
    saw_seeking_event: bool,
}

pub struct Player {
    pub state: State,
    api: &'static MpvApi,
    handle: *mut c_void,
    renderer: Option<SoftwareRenderer>,
    wakeup_box: Option<*mut Box<dyn Fn() + Send + Sync>>,
    last_state: Option<Instant>,
    last_tracks: Option<Instant>,
    pending_seek: Option<PendingSeek>,
}

unsafe impl Send for Player {}

impl Player {
    pub fn new(silent: bool) -> Result<Self, String> {
        ensure_c_numeric_locale();
        let api = load_api()?;
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err("mpv_create failed".into());
        }
        let mut player = Self {
            state: State::default(),
            api,
            handle,
            renderer: None,
            wakeup_box: None,
            last_state: None,
            last_tracks: None,
            pending_seek: None,
        };

        let mut options = vec![
            ("vo", "libmpv"),
            ("idle", "yes"),
            ("keep-open", "yes"),
            ("terminal", "no"),
            ("config", "no"),
            ("input-default-bindings", "no"),
            ("osc", "no"),
            ("osd-level", "0"),
            ("volume", "80"),
        ];
        if silent {
            options.push(("ao", "null"));
        }
        for (k, v) in options {
            if let Err(err) = player.set_option(k, v) {
                player.close();
                return Err(format!("MPV {k}: {err}"));
            }
        }
        let init_code = unsafe { (api.initialize)(player.handle) };
        if let Err(err) = api.check(init_code) {
            player.close();
            return Err(err);
        }
        match SoftwareRenderer::new(api, player.handle) {
            Ok(renderer) => player.renderer = Some(renderer),
            Err(err) => {
                player.close();
                return Err(err);
            }
        }
        Ok(player)
    }

    fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        let cname = CString::new(name).map_err(|_| "选项名包含空字符".to_owned())?;
        let cval = CString::new(value).map_err(|_| "选项值包含空字符".to_owned())?;
        let code =
            unsafe { (self.api.set_option_string)(self.handle, cname.as_ptr(), cval.as_ptr()) };
        self.api.check(code)
    }

    pub fn set_wakeup_callback(&mut self, callback: impl Fn() + Send + Sync + 'static) {
        if self.handle.is_null() {
            return;
        }
        self.clear_wakeup_callback();
        let boxed: Box<Box<dyn Fn() + Send + Sync>> = Box::new(Box::new(callback));
        let raw = Box::into_raw(boxed);
        self.wakeup_box = Some(raw);
        unsafe {
            (self.api.set_wakeup_callback)(
                self.handle,
                Some(boxed_wakeup_thunk),
                raw.cast::<c_void>(),
            );
        }
    }

    pub fn set_render_wakeup_callback(&mut self, callback: impl Fn() + Send + Sync + 'static) {
        if let Some(renderer) = &mut self.renderer {
            renderer.set_update_callback(callback);
        }
    }

    fn clear_wakeup_callback(&mut self) {
        if let Some(raw) = self.wakeup_box.take() {
            if !self.handle.is_null() {
                unsafe {
                    (self.api.set_wakeup_callback)(self.handle, None, ptr::null_mut());
                }
            }
            unsafe {
                drop(Box::from_raw(raw));
            }
        }
    }

    fn take_renderer(&mut self) -> Option<SoftwareRenderer> {
        self.renderer.take()
    }

    pub fn open(&mut self, path: &str, position: f64) -> Result<(), String> {
        self.open_with_pause(path, position, false)
    }

    pub fn open_paused(&mut self, path: &str, position: f64) -> Result<(), String> {
        self.open_with_pause(path, position, true)
    }

    fn open_paused_at(&mut self, path: &str, start_opt: &str) -> Result<(), String> {
        self.open_with_start_opt(path, start_opt, true)
    }

    fn open_with_pause(&mut self, path: &str, position: f64, paused: bool) -> Result<(), String> {
        let start = if position.is_finite() && position > 0.0 {
            position
        } else {
            0.0
        };
        let start_opt = format!("start={start:.3}");
        self.open_with_start_opt(path, &start_opt, paused)
    }

    fn open_with_start_opt(
        &mut self,
        path: &str,
        start_opt: &str,
        paused: bool,
    ) -> Result<(), String> {
        let clean = validate_local_file(path)?;
        if paused {
            self.set("pause", "yes")?;
        }
        self.command(&["loadfile", &clean, "replace", "-1", start_opt])?;
        self.state = State {
            volume: self.state.volume,
            speed: self.state.speed,
            ..State::default()
        };
        self.pending_seek = None;
        self.last_state = None;
        self.last_tracks = None;
        self.set("pause", if paused { "yes" } else { "no" })
    }

    pub fn set(&self, name: &str, value: &str) -> Result<(), String> {
        if self.handle.is_null() {
            return Err("播放器已关闭".into());
        }
        let cname = CString::new(name).map_err(|_| "属性名包含空字符".to_owned())?;
        let cval = CString::new(value).map_err(|_| "属性值包含空字符".to_owned())?;
        let code =
            unsafe { (self.api.set_property_string)(self.handle, cname.as_ptr(), cval.as_ptr()) };
        self.api.check(code)
    }

    pub fn command(&self, args: &[&str]) -> Result<(), String> {
        if self.handle.is_null() {
            return Err("播放器已关闭".into());
        }
        let mut cstrings = Vec::with_capacity(args.len());
        for &arg in args {
            cstrings.push(CString::new(arg).map_err(|_| "MPV 参数包含空字符".to_owned())?);
        }
        let mut ptrs: Vec<*const c_char> = cstrings.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(ptr::null());
        let code = unsafe { (self.api.command)(self.handle, ptrs.as_ptr()) };
        self.api.check(code)
    }

    pub fn clear_pending_seek(&mut self) {
        self.pending_seek = None;
        self.state.seeking = false;
    }

    pub fn seek(&mut self, seconds: f64) -> Result<(), String> {
        if !seconds.is_finite() {
            return Err("无效的播放位置".into());
        }
        let clamped = if self.state.duration > 0.0 {
            seconds.clamp(0.0, self.state.duration)
        } else {
            seconds.max(0.0)
        };
        let target = format!("{clamped:.3}");
        let res = self.command(&["seek", &target, "absolute+exact"]);
        if res.is_ok() {
            self.pending_seek = Some(PendingSeek {
                target: clamped,
                started: Instant::now(),
                saw_seeking_event: false,
            });
            self.state.position = clamped;
            self.state.ended = false;
            self.state.seeking = true;
            self.last_state = None;
        }
        res
    }

    pub fn add_subtitle(&mut self, path: &str) -> Result<(), String> {
        let clean = validate_local_file(path)?;
        self.last_tracks = None;
        self.command(&["sub-add", &clean, "select"])
    }

    fn number(&self, name: &CStr) -> f64 {
        let mut value = 0.0_f64;
        unsafe {
            (self.api.get_property)(
                self.handle,
                name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&raw mut value).cast::<c_void>(),
            );
        }
        value
    }

    fn flag(&self, name: &CStr) -> bool {
        let mut value = 0_i32;
        unsafe {
            (self.api.get_property)(
                self.handle,
                name.as_ptr(),
                MPV_FORMAT_FLAG,
                (&raw mut value).cast::<c_void>(),
            );
        }
        value != 0
    }

    fn text(&self, name: &CStr) -> String {
        unsafe {
            let ptr = (self.api.get_property_string)(self.handle, name.as_ptr());
            if ptr.is_null() {
                return String::new();
            }
            let text = CStr::from_ptr(ptr).to_string_lossy().into_owned();
            (self.api.free)(ptr.cast::<c_void>());
            text
        }
    }

    pub fn poll(&mut self) -> Result<(), String> {
        if self.handle.is_null() {
            return Err("播放器已关闭".into());
        }
        for _ in 0..128 {
            let ev_ptr = unsafe { (self.api.wait_event)(self.handle, 0.0) };
            if ev_ptr.is_null() {
                break;
            }
            let ev = unsafe { &*ev_ptr };
            if ev.event_id == MPV_EVENT_NONE {
                break;
            }
            match ev.event_id {
                MPV_EVENT_FILE_LOADED => {
                    self.state.loaded = true;
                    self.clear_pending_seek();
                    self.last_state = None;
                    self.last_tracks = None;
                }
                MPV_EVENT_SEEK => {
                    if let Some(ps) = &mut self.pending_seek {
                        ps.saw_seeking_event = true;
                    }
                    self.state.seeking = true;
                    self.last_state = None;
                }
                MPV_EVENT_PLAYBACK_RESTART => {
                    if self
                        .pending_seek
                        .as_ref()
                        .is_some_and(|ps| ps.saw_seeking_event)
                    {
                        self.pending_seek = None;
                    }
                    self.last_state = None;
                }
                MPV_EVENT_END_FILE => {
                    self.clear_pending_seek();
                    if !ev.data.is_null() {
                        let end = unsafe { *(ev.data.cast::<MpvEndFileEvent>()) };
                        if end.reason == MPV_END_FILE_REASON_ERROR {
                            self.state.loaded = false;
                            let detail = self
                                .api
                                .check(end.error)
                                .err()
                                .unwrap_or_else(|| "解码错误".into());
                            return Err(format!("无法播放：{detail}"));
                        }
                    }
                }
                _ => {}
            }
        }

        let now = Instant::now();
        if self
            .last_state
            .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(80))
        {
            self.last_state = Some(now);
            let mpv_seeking = self.flag(c"seeking");
            let mpv_pos = self.number(c"time-pos");
            if let Some(ps) = &mut self.pending_seek {
                if mpv_seeking {
                    ps.saw_seeking_event = true;
                }
                let finished = ps.saw_seeking_event && !mpv_seeking;
                let landed = !mpv_seeking && (mpv_pos - ps.target).abs() <= 1.5;
                let timed_out = ps.started.elapsed() >= Duration::from_millis(600);
                if finished || landed || timed_out {
                    self.pending_seek = None;
                }
            }
            let still_seeking = mpv_seeking || self.pending_seek.is_some();
            self.state.seeking = still_seeking;
            if !still_seeking {
                self.state.position = mpv_pos;
                self.state.ended = self.flag(c"eof-reached");
            }
            self.state.duration = self.number(c"duration");
            self.state.paused = self.flag(c"pause");
            self.state.muted = self.flag(c"mute");
            self.state.volume = self.number(c"volume");
            self.state.speed = self.number(c"speed");
            self.state.width = self.number(c"dwidth") as i32;
            self.state.height = self.number(c"dheight") as i32;
        }

        if self.state.loaded
            && self
                .last_tracks
                .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1))
        {
            self.last_tracks = Some(now);
            self.state.title = self.text(c"media-title");
            self.state.codec = self.text(c"video-codec");
            let count = (self.number(c"track-list/count") as usize).min(128);
            let mut tracks = Vec::with_capacity(count);
            for i in 0..count {
                let id_key = CString::new(format!("track-list/{i}/id")).expect("cstr");
                let type_key = CString::new(format!("track-list/{i}/type")).expect("cstr");
                let title_key = CString::new(format!("track-list/{i}/title")).expect("cstr");
                let lang_key = CString::new(format!("track-list/{i}/lang")).expect("cstr");
                let sel_key = CString::new(format!("track-list/{i}/selected")).expect("cstr");
                tracks.push(Track {
                    id: self.number(&id_key) as i32,
                    kind: self.text(&type_key),
                    title: self.text(&title_key),
                    language: self.text(&lang_key),
                    selected: self.flag(&sel_key),
                });
            }
            self.state.tracks = tracks;
        }
        Ok(())
    }

    pub fn frame_rgbx(&mut self, width: u32, height: u32) -> Result<Option<&FrameBuffer>, String> {
        if !self.state.loaded {
            return Ok(None);
        }
        let Some(renderer) = &mut self.renderer else {
            return Ok(None);
        };
        renderer.render_frame(width, height, false)
    }

    pub fn frame(&mut self, width: u32, height: u32) -> Result<Option<RgbaImage>, String> {
        Ok(self.frame_rgbx(width, height)?.map(FrameBuffer::to_rgba_image))
    }

    pub fn close(&mut self) {
        self.clear_pending_seek();
        if let Some(mut renderer) = self.renderer.take() {
            renderer.close();
        }
        self.clear_wakeup_callback();
        if !self.handle.is_null() {
            unsafe {
                (self.api.terminate_destroy)(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.close();
    }
}

// ---- Background frame Decoder ---------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    Cancelled,
    DeadlineExceeded,
    Closed,
    PreviewPending,
    Media(String),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(f, "预览请求已取消"),
            Self::DeadlineExceeded => write!(f, "视频取帧超时"),
            Self::Closed => write!(f, "缩略图解码器已关闭"),
            Self::PreviewPending => write!(f, "等待优先处理预览"),
            Self::Media(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for DecodeError {}

#[derive(Default)]
struct WakeSignal {
    seq: Mutex<u64>,
    cvar: Condvar,
}

impl WakeSignal {
    fn notify(&self) {
        if let Ok(mut seq) = self.seq.lock() {
            *seq = seq.wrapping_add(1);
            self.cvar.notify_all();
        }
    }

    fn snapshot(&self) -> u64 {
        *self.seq.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait_since(&self, seen: u64, timeout: Option<Duration>) {
        let guard = self.seq.lock().unwrap_or_else(|e| e.into_inner());
        if *guard != seen {
            return;
        }
        match timeout {
            Some(dur) => {
                drop(self.cvar.wait_timeout(guard, dur));
            }
            None => {
                drop(self.cvar.wait(guard));
            }
        }
    }
}

/// Cooperative cancellation token with an optional deadline. Attaches to the
/// decoder's `WakeSignal` while in flight so cancelling wakes any blocked wait.
#[derive(Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
    deadline: Option<Instant>,
    waker: Arc<Mutex<Option<Arc<WakeSignal>>>>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            deadline: Instant::now().checked_add(timeout),
            waker: Arc::new(Mutex::new(None)),
        }
    }

    pub fn child_with_timeout(&self, timeout: Duration) -> Self {
        let child_deadline = Instant::now().checked_add(timeout);
        let deadline = match (self.deadline, child_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        Self {
            cancelled: Arc::clone(&self.cancelled),
            deadline,
            waker: Arc::clone(&self.waker),
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(guard) = self.waker.lock()
            && let Some(waker) = guard.as_ref()
        {
            waker.notify();
        }
    }

    fn attach(&self, signal: &Arc<WakeSignal>) {
        if let Ok(mut guard) = self.waker.lock() {
            *guard = Some(Arc::clone(signal));
        }
    }

    pub fn check(&self) -> Result<(), DecodeError> {
        if self.cancelled.load(Ordering::SeqCst) {
            return Err(DecodeError::Cancelled);
        }
        if let Some(deadline) = self.deadline
            && Instant::now() >= deadline
        {
            return Err(DecodeError::DeadlineExceeded);
        }
        Ok(())
    }

    fn remaining(&self) -> Option<Duration> {
        self.deadline
            .map(|d| d.saturating_duration_since(Instant::now()))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RequestKind {
    Preview,
    Presample,
    Thumbnail,
}

struct DecodeRequest {
    token: CancelToken,
    path: String,
    second: f64,
    kind: RequestKind,
    reply: mpsc::SyncSender<Result<PreviewFrame, DecodeError>>,
}

struct RenderJob {
    width: u32,
    height: u32,
    reply: mpsc::SyncSender<Result<SharedFrame, DecodeError>>,
}

#[derive(Clone, PartialEq, Eq)]
struct FileIdentity {
    path: String,
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

impl FileIdentity {
    fn of(path: &str, meta: &fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            path: path.to_owned(),
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            dev: meta.dev(),
            #[cfg(unix)]
            ino: meta.ino(),
        }
    }
}

struct DecoderQueues {
    preview: std::collections::VecDeque<DecodeRequest>,
    presample: std::collections::VecDeque<DecodeRequest>,
    thumbnails: std::collections::VecDeque<DecodeRequest>,
}

/// Owns one lazy, silent `libmpv` instance. Requests are prioritized as
/// `Preview > Presample > Thumbnail`; returned frames are owned by callers
/// and never mutated later.
pub struct Decoder {
    queues: Arc<Mutex<DecoderQueues>>,
    wake: Arc<WakeSignal>,
    stopped: Arc<AtomicBool>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub fn new() -> Self {
        let queues = Arc::new(Mutex::new(DecoderQueues {
            preview: std::collections::VecDeque::new(),
            presample: std::collections::VecDeque::new(),
            thumbnails: std::collections::VecDeque::new(),
        }));
        let wake = Arc::new(WakeSignal::default());
        let stopped = Arc::new(AtomicBool::new(false));

        let q_clone = Arc::clone(&queues);
        let w_clone = Arc::clone(&wake);
        let s_clone = Arc::clone(&stopped);
        let handle = thread::Builder::new()
            .name("vetra-mpv-decoder".into())
            .spawn(move || decoder_loop(q_clone, w_clone, s_clone))
            .expect("spawn decoder thread");

        Self {
            queues,
            wake,
            stopped,
            worker: Mutex::new(Some(handle)),
        }
    }

    pub fn preview_frame(
        &self,
        token: &CancelToken,
        path: &str,
        second: f64,
    ) -> Result<PreviewFrame, DecodeError> {
        self.request(token, path, second, RequestKind::Preview)
    }

    pub fn presample_keyframe(
        &self,
        token: &CancelToken,
        path: &str,
        second: f64,
    ) -> Result<PreviewFrame, DecodeError> {
        self.request(token, path, second, RequestKind::Presample)
    }

    pub fn preview(
        &self,
        token: &CancelToken,
        path: &str,
        second: f64,
    ) -> Result<RgbaImage, DecodeError> {
        self.preview_frame(token, path, second)
            .map(|pf| pf.frame.to_rgba_image())
    }

    pub fn thumbnail(&self, token: &CancelToken, path: &str) -> Result<RgbaImage, DecodeError> {
        self.request(token, path, 0.0, RequestKind::Thumbnail)
            .map(|pf| pf.frame.to_rgba_image())
    }

    fn request(
        &self,
        token: &CancelToken,
        path: &str,
        second: f64,
        kind: RequestKind,
    ) -> Result<PreviewFrame, DecodeError> {
        token.check()?;
        if !second.is_finite() || second < 0.0 {
            return Err(DecodeError::Media("无效的预览时间".into()));
        }
        if self.stopped.load(Ordering::SeqCst) {
            return Err(DecodeError::Closed);
        }
        token.attach(&self.wake);

        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        {
            let mut q = self.queues.lock().unwrap_or_else(|e| e.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return Err(DecodeError::Closed);
            }
            let req = DecodeRequest {
                token: token.clone(),
                path: path.to_owned(),
                second,
                kind,
                reply: reply_tx,
            };
            match kind {
                RequestKind::Preview => q.preview.push_back(req),
                RequestKind::Presample => q.presample.push_back(req),
                RequestKind::Thumbnail => q.thumbnails.push_back(req),
            }
        }
        self.wake.notify();

        loop {
            if self.stopped.load(Ordering::SeqCst) {
                return Err(DecodeError::Closed);
            }
            token.check()?;
            let wait = token
                .remaining()
                .unwrap_or(Duration::from_millis(50))
                .min(Duration::from_millis(50));
            match reply_rx.recv_timeout(wait) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    token.check()?;
                    return Err(DecodeError::Closed);
                }
            }
        }
    }

    pub fn close(&self) {
        if !self.stopped.swap(true, Ordering::SeqCst) {
            self.wake.notify();
        }
        if let Ok(mut guard) = self.worker.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.close();
    }
}

struct ActiveDecoder {
    player: Player,
    render_tx: mpsc::SyncSender<RenderJob>,
    render_stop: Arc<AtomicBool>,
    render_wake: Arc<WakeSignal>,
    render_thread: Option<JoinHandle<()>>,
    loaded_file: Option<FileIdentity>,
}

impl ActiveDecoder {
    fn initialize(controller_wake: &Arc<WakeSignal>) -> Result<Self, DecodeError> {
        let mut player = Player::new(true).map_err(DecodeError::Media)?;
        let wake = Arc::clone(controller_wake);
        player.set_wakeup_callback(move || wake.notify());

        for (k, v) in [
            ("aid", "no"),
            ("sid", "no"),
            ("sub-auto", "no"),
            ("audio-file-auto", "no"),
            ("resume-playback", "no"),
            ("hwdec", "no"),
            ("vd-lavc-threads", "2"),
            ("video-timing-offset", "0"),
        ] {
            player.set(k, v).map_err(DecodeError::Media)?;
        }

        let mut renderer = player
            .take_renderer()
            .ok_or_else(|| DecodeError::Media("缺少渲染上下文".into()))?;
        let render_wake = Arc::new(WakeSignal::default());
        let rw_cb = Arc::clone(&render_wake);
        renderer.set_update_callback(move || rw_cb.notify());

        let (render_tx, render_rx) = mpsc::sync_channel::<RenderJob>(1);
        let render_stop = Arc::new(AtomicBool::new(false));
        let rs_clone = Arc::clone(&render_stop);
        let rw_loop = Arc::clone(&render_wake);

        let render_thread = thread::Builder::new()
            .name("vetra-mpv-decoder-render".into())
            .spawn(move || {
                let mut w = 16_u32;
                let mut h = 16_u32;
                while !rs_clone.load(Ordering::SeqCst) {
                    let seen = rw_loop.snapshot();
                    while let Ok(job) = render_rx.try_recv() {
                        w = job.width;
                        h = job.height;
                        let result = renderer
                            .render_frame(w, h, true)
                            .map_err(DecodeError::Media)
                            .and_then(|opt| {
                                opt.map(FrameBuffer::to_shared_frame)
                                    .ok_or_else(|| DecodeError::Media("未能生成画面帧".into()))
                            });
                        let _ = job.reply.send(result);
                    }
                    if rs_clone.load(Ordering::SeqCst) {
                        break;
                    }
                    let _ = renderer.render_frame(w, h, false);
                    rw_loop.wait_since(seen, Some(Duration::from_millis(100)));
                }
                renderer.close();
            })
            .map_err(|e| DecodeError::Media(format!("启动渲染线程失败：{e}")))?;

        Ok(Self {
            player,
            render_tx,
            render_stop,
            render_wake,
            render_thread: Some(render_thread),
            loaded_file: None,
        })
    }

    fn shutdown(&mut self) {
        let _ = self.player.command(&["stop"]);
        self.player.clear_wakeup_callback();
        self.render_stop.store(true, Ordering::SeqCst);
        self.render_wake.notify();
        if let Some(handle) = self.render_thread.take() {
            let _ = handle.join();
        }
        self.player.close();
    }
}

impl Drop for ActiveDecoder {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn decoder_loop(
    queues: Arc<Mutex<DecoderQueues>>,
    wake: Arc<WakeSignal>,
    stopped: Arc<AtomicBool>,
) {
    let mut active: Option<ActiveDecoder> = None;

    let check_interrupt = |req: &DecodeRequest| -> Result<(), DecodeError> {
        if stopped.load(Ordering::SeqCst) {
            return Err(DecodeError::Closed);
        }
        req.token.check()?;
        match req.kind {
            RequestKind::Preview => {}
            RequestKind::Presample => {
                let q = queues.lock().unwrap_or_else(|e| e.into_inner());
                if !q.preview.is_empty() {
                    return Err(DecodeError::PreviewPending);
                }
            }
            RequestKind::Thumbnail => {
                let q = queues.lock().unwrap_or_else(|e| e.into_inner());
                if !q.preview.is_empty() || !q.presample.is_empty() {
                    return Err(DecodeError::PreviewPending);
                }
            }
        }
        Ok(())
    };

    while !stopped.load(Ordering::SeqCst) {
        let seen = wake.snapshot();
        let next_req = {
            let mut q = queues.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(p) = q.preview.pop_front() {
                Some(p)
            } else if let Some(ps) = q.presample.pop_front() {
                Some(ps)
            } else {
                q.thumbnails.pop_front()
            }
        };

        let Some(mut req) = next_req else {
            if let Some(dec) = &mut active {
                drain_events(&dec.player);
            }
            wake.wait_since(seen, None);
            continue;
        };

        let outcome: Result<PreviewFrame, DecodeError> = (|| {
            check_interrupt(&req)?;
            req.path = validate_local_file(&req.path).map_err(DecodeError::Media)?;
            if active.is_none() {
                active = Some(ActiveDecoder::initialize(&wake)?);
            }
            let dec = active.as_mut().expect("initialized");
            decode_one(dec, &req, &wake, &check_interrupt)
        })();

        match outcome {
            Ok(frame) => {
                let _ = req.reply.send(Ok(frame));
            }
            Err(DecodeError::PreviewPending) => {
                let mut q = queues.lock().unwrap_or_else(|e| e.into_inner());
                match req.kind {
                    RequestKind::Preview => q.preview.push_front(req),
                    RequestKind::Presample => q.presample.push_front(req),
                    RequestKind::Thumbnail => q.thumbnails.push_front(req),
                }
            }
            Err(DecodeError::Cancelled) => {
                let _ = req.reply.send(Err(DecodeError::Cancelled));
            }
            Err(err) => {
                if let Some(dec) = &mut active {
                    let _ = dec.player.command(&["stop"]);
                    dec.loaded_file = None;
                }
                let _ = req.reply.send(Err(err));
            }
        }
    }
    drop(active);
}

fn drain_events(player: &Player) {
    if player.handle.is_null() {
        return;
    }
    loop {
        let ev = unsafe { (player.api.wait_event)(player.handle, 0.0) };
        if ev.is_null() || unsafe { (*ev).event_id } == MPV_EVENT_NONE {
            break;
        }
    }
}

fn decode_one(
    dec: &mut ActiveDecoder,
    req: &DecodeRequest,
    wake: &Arc<WakeSignal>,
    check_interrupt: &impl Fn(&DecodeRequest) -> Result<(), DecodeError>,
) -> Result<PreviewFrame, DecodeError> {
    check_interrupt(req)?;
    let meta = fs::metadata(&req.path)
        .map_err(|e| DecodeError::Media(format!("{}: {e}", req.path)))?;
    let identity = FileIdentity::of(&req.path, &meta);

    let (panscan, width, height) = match req.kind {
        RequestKind::Thumbnail => ("1", 480_u32, 270_u32),
        RequestKind::Preview | RequestKind::Presample => ("0", 320_u32, 180_u32),
    };
    dec.player
        .set("panscan", panscan)
        .map_err(DecodeError::Media)?;
    drain_events(&dec.player);

    if req.kind == RequestKind::Thumbnail {
        return decode_thumbnail(dec, req, wake, check_interrupt, identity, width, height);
    }

    let loaded = dec.loaded_file.as_ref() == Some(&identity);
    let saw_seek = !loaded;
    if loaded {
        let seek_mode = match req.kind {
            RequestKind::Presample => "absolute+keyframes",
            RequestKind::Preview | RequestKind::Thumbnail => "absolute+exact",
        };
        let target = format!("{:.3}", req.second);
        dec.player
            .command(&["seek", &target, seek_mode])
            .map_err(DecodeError::Media)?;
    } else {
        dec.loaded_file = None;
        dec.player
            .open_paused(&req.path, req.second)
            .map_err(DecodeError::Media)?;
    }

    wait_and_render_frame(
        dec,
        req,
        wake,
        check_interrupt,
        &identity,
        width,
        height,
        loaded,
        saw_seek,
    )?
    .ok_or_else(|| DecodeError::Media("无法读取视频画面".into()))
}

fn clamp_thumbnail_target(duration: f64, frac: f64) -> f64 {
    if !duration.is_finite() || duration <= 0.0 {
        return 0.0;
    }
    let max_pos = (duration - 0.05).max(0.0);
    (duration * frac).clamp(0.0, max_pos)
}

fn decode_thumbnail(
    dec: &mut ActiveDecoder,
    req: &DecodeRequest,
    wake: &Arc<WakeSignal>,
    check_interrupt: &impl Fn(&DecodeRequest) -> Result<(), DecodeError>,
    identity: FileIdentity,
    width: u32,
    height: u32,
) -> Result<PreviewFrame, DecodeError> {
    let already_loaded = dec.loaded_file.as_ref() == Some(&identity);
    let first = if already_loaded {
        let duration = dec.player.number(c"duration");
        let target = clamp_thumbnail_target(duration, THUMBNAIL_PRIMARY_FRAC);
        let target_arg = format!("{target:.3}");
        dec.player
            .command(&["seek", &target_arg, "absolute+exact"])
            .map_err(DecodeError::Media)?;
        wait_and_render_frame(
            dec,
            req,
            wake,
            check_interrupt,
            &identity,
            width,
            height,
            true,
            false,
        )?
    } else {
        dec.loaded_file = None;
        dec.player
            .open_paused_at(&req.path, THUMBNAIL_PRIMARY_START)
            .map_err(DecodeError::Media)?;
        match wait_and_render_frame(
            dec,
            req,
            wake,
            check_interrupt,
            &identity,
            width,
            height,
            false,
            true,
        )? {
            Some(frame) => Some(frame),
            None => {
                drain_events(&dec.player);
                dec.loaded_file = None;
                dec.player
                    .open_paused(&req.path, 0.0)
                    .map_err(DecodeError::Media)?;
                wait_and_render_frame(
                    dec,
                    req,
                    wake,
                    check_interrupt,
                    &identity,
                    width,
                    height,
                    false,
                    true,
                )?
            }
        }
    };

    let first = first.ok_or_else(|| DecodeError::Media("无法读取视频画面".into()))?;
    let first_metrics = first.frame.thumbnail_metrics();
    if first_metrics.is_informative() {
        return Ok(first);
    }

    let duration = dec.player.number(c"duration");
    if !duration.is_finite() || duration <= 0.2 {
        return Ok(first);
    }

    let mut tried = Vec::with_capacity(THUMBNAIL_FALLBACK_FRACS.len() + 1);
    tried.push(first.actual_second);
    let mut best = first;
    let mut best_score = first_metrics.score();

    for frac in THUMBNAIL_FALLBACK_FRACS {
        let target = clamp_thumbnail_target(duration, frac);
        if tried.iter().any(|&sec| (sec - target).abs() < 0.05) {
            continue;
        }
        tried.push(target);
        drain_events(&dec.player);
        let target_arg = format!("{target:.3}");
        dec.player
            .command(&["seek", &target_arg, "absolute+exact"])
            .map_err(DecodeError::Media)?;
        let Some(candidate) = wait_and_render_frame(
            dec,
            req,
            wake,
            check_interrupt,
            &identity,
            width,
            height,
            true,
            false,
        )?
        else {
            break;
        };
        tried.push(candidate.actual_second);
        let metrics = candidate.frame.thumbnail_metrics();
        if metrics.is_informative() {
            return Ok(candidate);
        }
        let score = metrics.score();
        if score > best_score + 1.0 {
            best = candidate;
            best_score = score;
        }
    }

    Ok(best)
}

#[allow(clippy::too_many_arguments)]
fn wait_and_render_frame(
    dec: &mut ActiveDecoder,
    req: &DecodeRequest,
    wake: &Arc<WakeSignal>,
    check_interrupt: &impl Fn(&DecodeRequest) -> Result<(), DecodeError>,
    identity: &FileIdentity,
    width: u32,
    height: u32,
    mut loaded: bool,
    mut saw_seek: bool,
) -> Result<Option<PreviewFrame>, DecodeError> {
    let mut ready = false;
    loop {
        check_interrupt(req)?;
        let seen = wake.snapshot();

        for _ in 0..128 {
            let ev_ptr = unsafe { (dec.player.api.wait_event)(dec.player.handle, 0.0) };
            if ev_ptr.is_null() {
                break;
            }
            let ev = unsafe { &*ev_ptr };
            if ev.event_id == MPV_EVENT_NONE {
                break;
            }
            match ev.event_id {
                MPV_EVENT_FILE_LOADED => {
                    if dec.player.text(c"vid") == "no" {
                        dec.loaded_file = None;
                        return Err(DecodeError::Media("文件没有可解码的视频轨道".into()));
                    }
                    loaded = true;
                    ready = false;
                    dec.loaded_file = Some(identity.clone());
                }
                MPV_EVENT_SEEK => {
                    saw_seek = true;
                    ready = false;
                }
                MPV_EVENT_PLAYBACK_RESTART => {
                    if loaded && saw_seek {
                        ready = true;
                    }
                }
                MPV_EVENT_END_FILE if !ev.data.is_null() => {
                    let end = unsafe { *(ev.data.cast::<MpvEndFileEvent>()) };
                    if end.error < 0 {
                        let msg = dec
                            .player
                            .api
                            .check(end.error)
                            .err()
                            .unwrap_or_else(|| "无法读取视频画面".into());
                        return Err(DecodeError::Media(msg));
                    }
                    if end.reason == MPV_END_FILE_REASON_ERROR {
                        return Err(DecodeError::Media("无法读取视频画面".into()));
                    }
                    if end.reason == MPV_END_FILE_REASON_EOF {
                        dec.loaded_file = None;
                        return Ok(None);
                    }
                }
                _ => {}
            }
        }

        if ready && !dec.player.flag(c"seeking") {
            let actual_second = dec.player.number(c"time-pos");
            let (reply_tx, reply_rx) = mpsc::sync_channel(1);
            dec.render_tx
                .send(RenderJob {
                    width,
                    height,
                    reply: reply_tx,
                })
                .map_err(|_| DecodeError::Closed)?;
            dec.render_wake.notify();

            loop {
                check_interrupt(req)?;
                let wait = req
                    .token
                    .remaining()
                    .unwrap_or(Duration::from_millis(25))
                    .min(Duration::from_millis(25));
                match reply_rx.recv_timeout(wait) {
                    Ok(res) => {
                        check_interrupt(req)?;
                        let frame = res?;
                        dec.loaded_file = Some(identity.clone());
                        return Ok(Some(PreviewFrame {
                            frame,
                            actual_second,
                        }));
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Err(DecodeError::Closed),
                }
            }
        }

        let wait = req.token.remaining().map(|d| d.min(Duration::from_millis(50)));
        wake.wait_since(seen, wait.or(Some(Duration::from_millis(50))));
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    fn run_ffmpeg(args: &[&str]) {
        let out = Command::new("ffmpeg")
            .args(args)
            .output()
            .expect("ffmpeg must be installed for integration fixtures");
        assert!(
            out.status.success(),
            "ffmpeg failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn playback_decode_seek_tracks_subtitles_screenshot_and_eof() {
        let dir = tempfile::tempdir().expect("tempdir");
        let video = dir.path().join("a video 测试.mkv");
        let video_str = video.to_str().expect("utf8");
        run_ffmpeg(&[
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440",
            "-t",
            "5",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
            video_str,
        ]);

        let mut p = Player::new(true).expect("new silent player");
        assert!(p.open("https://example.com/video.mp4", 0.0).is_err());
        assert!(
            p.open(dir.path().join("missing.mkv").to_str().unwrap(), 0.0)
                .is_err()
        );
        p.open(video_str, 1.0).expect("open valid local video");

        let wait = |p: &mut Player, mut check: Box<dyn FnMut(&mut Player) -> bool>| {
            let deadline = Instant::now() + Duration::from_secs(8);
            while Instant::now() < deadline {
                p.poll().expect("poll");
                if check(p) {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("playback timed out: {:?}", p.state);
        };

        let mut colored = false;
        wait(
            &mut p,
            Box::new(|p| {
                if let Some(img) = p.frame(320, 180).expect("frame") {
                    for px in img.as_raw().as_chunks::<4>().0 {
                        if px[0] > 20 && px[1] > 20 {
                            colored = true;
                            break;
                        }
                    }
                }
                colored && p.state.duration > 4.0 && p.state.position >= 1.0
            }),
        );

        p.set("pause", "yes").expect("pause");
        p.seek(2.0).expect("seek 2s");
        wait(
            &mut p,
            Box::new(|p| p.state.paused && p.state.position > 1.8 && p.state.position < 2.3),
        );

        p.set("volume", "37").expect("volume");
        p.set("speed", "1.5").expect("speed");
        wait(
            &mut p,
            Box::new(|p| (p.state.volume - 37.0).abs() < 0.5 && (p.state.speed - 1.5).abs() < 0.05),
        );
        assert!(p.state.tracks.len() >= 2, "tracks: {:?}", p.state.tracks);

        let sub = dir.path().join("sub 测试.srt");
        fs::write(
            &sub,
            "1\n00:00:00,000 --> 00:00:05,000\nVetra subtitle\n",
        )
        .expect("write srt");
        p.add_subtitle(sub.to_str().unwrap()).expect("add subtitle");
        wait(
            &mut p,
            Box::new(|p| p.state.tracks.iter().any(|t| t.kind == "sub" && t.selected)),
        );

        let shot = dir.path().join("snapshot.png");
        p.command(&["screenshot-to-file", shot.to_str().unwrap(), "subtitles"])
            .expect("screenshot");
        let png = fs::read(&shot).expect("read screenshot");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));

        p.seek(4.7).expect("seek near end");
        p.set("pause", "no").expect("resume");
        wait(&mut p, Box::new(|p| p.state.ended));

        p.close();
        p.close();
    }

    fn assert_channel_dominant(img: &RgbaImage, x: u32, y: u32, channel: usize) {
        let px = img.get_pixel(x, y).0;
        let vals = [px[0] as i32, px[1] as i32, px[2] as i32];
        assert!(
            vals[channel] >= 180
                && vals[channel] >= vals[(channel + 1) % 3] + 80
                && vals[channel] >= vals[(channel + 2) % 3] + 80,
            "unexpected pixel {:?} at ({x}, {y}), expected channel {channel}",
            px
        );
    }

    #[test]
    fn decoder_previews_thumbnails_concurrency_preemption_and_replacement() {
        let dir = tempfile::tempdir().expect("tempdir");
        let make_fixture = |name: &str, filter: &str, secs: &str| -> String {
            let path = dir.path().join(name);
            let s = path.to_str().unwrap().to_owned();
            run_ffmpeg(&[
                "-v", "error", "-f", "lavfi", "-i", filter, "-t", secs, "-c:v", "mpeg4",
                "-threads", "1", &s,
            ]);
            s
        };

        let video = make_fixture(
            "colors.mkv",
            "color=c=red:s=320x180:r=24,drawbox=color=lime:t=fill:enable='between(t,2,4)',drawbox=color=blue:t=fill:enable='gte(t,4)'",
            "6",
        );
        let portrait = make_fixture(
            "portrait.mkv",
            "color=c=red:s=160x240:r=24,drawbox=y=75:w=iw:h=90:color=lime:t=fill",
            "1",
        );
        let blue = make_fixture("blue.mkv", "color=c=blue:s=320x180:r=24", "1");

        let token = CancelToken::with_timeout(Duration::from_secs(15));
        let decoder = Arc::new(Decoder::new());

        let cancelled = CancelToken::new();
        cancelled.cancel();
        assert_eq!(
            decoder.preview(&cancelled, &video, 1.0).unwrap_err(),
            DecodeError::Cancelled
        );

        for invalid in [
            dir.path().to_str().unwrap(),
            dir.path().join("missing.mkv").to_str().unwrap(),
            "https://example.com/a.mp4",
        ] {
            assert!(decoder.preview(&token, invalid, 0.0).is_err());
        }

        let mut first: Option<RgbaImage> = None;
        for (sec, ch) in [(1.0, 0), (3.0, 1), (5.0, 2), (1.0, 0), (5.0, 2), (3.0, 1)] {
            let img = decoder.preview(&token, &video, sec).expect("preview");
            assert_eq!((img.width(), img.height()), (320, 180));
            assert_channel_dominant(&img, 160, 90, ch);
            if first.is_none() {
                first = Some(img);
            }
        }

        let p_img = decoder
            .preview(&token, &portrait, 0.0)
            .expect("portrait preview");
        assert_channel_dominant(&p_img, 160, 90, 1);
        let edge = p_img.get_pixel(0, 90).0;
        assert!(
            edge[0] <= 10 && edge[1] <= 10 && edge[2] <= 10,
            "portrait preview must letterbox/pillarbox: {:?}",
            edge
        );

        let t_img = decoder
            .thumbnail(&token, &portrait)
            .expect("portrait thumbnail");
        assert_eq!((t_img.width(), t_img.height()), (480, 270));
        assert_channel_dominant(&t_img, 240, 2, 1);
        assert_channel_dominant(&t_img, 240, 267, 1);

        let mut handles = Vec::new();
        for _ in 0..16 {
            let d = Arc::clone(&decoder);
            let t = token.clone();
            let v = video.clone();
            handles.push(thread::spawn(move || {
                let frame = d.thumbnail(&t, &v).expect("concurrent thumbnail");
                assert_channel_dominant(&frame, 240, 135, 0);
            }));
        }
        let preempt_img = decoder
            .preview(&token, &video, 3.0)
            .expect("preempting preview");
        assert_channel_dominant(&preempt_img, 160, 90, 1);
        for h in handles {
            h.join().expect("thumbnail worker join");
        }
        assert_channel_dominant(first.as_ref().unwrap(), 160, 90, 0);

        let blue_bytes = fs::read(&blue).expect("read blue");
        let replacement = dir.path().join("replacement.mkv");
        fs::write(&replacement, blue_bytes).expect("write replacement");
        fs::rename(&replacement, &video).expect("rename over video");
        let replaced_img = decoder
            .preview(&token, &video, 0.0)
            .expect("preview replaced file");
        assert_channel_dominant(&replaced_img, 160, 90, 2);

        decoder.close();
        decoder.close();
        assert_eq!(
            decoder.preview(&token, &video, 0.0).unwrap_err(),
            DecodeError::Closed
        );

        let idle = Decoder::new();
        idle.close();
    }

    #[test]
    fn decoder_recovers_after_corrupt_media_and_timeout() {
        let dir = tempfile::tempdir().expect("tempdir");
        let broken = dir.path().join("broken.mkv");
        fs::write(&broken, b"not a video").expect("write broken");
        let valid = dir.path().join("valid.mkv");
        run_ffmpeg(&[
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=320x180:r=24",
            "-t",
            "1",
            "-c:v",
            "mpeg4",
            "-threads",
            "1",
            valid.to_str().unwrap(),
        ]);

        let decoder = Decoder::new();
        let short = CancelToken::with_timeout(Duration::from_millis(20));
        assert!(decoder.preview(&short, broken.to_str().unwrap(), 0.0).is_err());

        let token = CancelToken::with_timeout(Duration::from_secs(5));
        decoder
            .preview(&token, valid.to_str().unwrap(), 0.0)
            .expect("recover valid 1");

        let err = decoder
            .preview(&token, broken.to_str().unwrap(), 0.0)
            .unwrap_err();
        assert_ne!(err, DecodeError::DeadlineExceeded);

        decoder
            .preview(&token, valid.to_str().unwrap(), 0.0)
            .expect("recover valid 2");

        let wide = dir.path().join("long-gop.mkv");
        run_ffmpeg(&[
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1920x1080:rate=24",
            "-t",
            "4",
            "-c:v",
            "mpeg4",
            "-g",
            "96",
            "-threads",
            "1",
            wide.to_str().unwrap(),
        ]);
        let tiny = token.child_with_timeout(Duration::from_millis(1));
        assert_eq!(
            decoder
                .preview(&tiny, wide.to_str().unwrap(), 3.5)
                .unwrap_err(),
            DecodeError::DeadlineExceeded
        );

        let recovered = decoder
            .preview(&token, valid.to_str().unwrap(), 0.0)
            .expect("recover after deadline");
        assert_channel_dominant(&recovered, 160, 90, 2);
    }

    #[test]
    fn presample_keyframe_preemption_and_cancel_without_reload() {
        let dir = tempfile::tempdir().expect("tempdir");
        let video = dir.path().join("multi.mkv");
        let video_str = video.to_str().unwrap().to_owned();
        run_ffmpeg(&[
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=320x180:r=24,drawbox=color=lime:t=fill:enable='between(t,2,4)',drawbox=color=blue:t=fill:enable='gte(t,4)'",
            "-t",
            "6",
            "-c:v",
            "mpeg4",
            "-g",
            "48",
            "-threads",
            "1",
            &video_str,
        ]);

        let decoder = Arc::new(Decoder::new());
        let token = CancelToken::with_timeout(Duration::from_secs(10));

        // 1. Presample keyframe returns valid RGBX PreviewFrame with finite actual_second.
        let ps = decoder
            .presample_keyframe(&token, &video_str, 4.5)
            .expect("presample");
        assert_eq!((ps.frame.width, ps.frame.height), (320, 180));
        assert!(ps.actual_second.is_finite() && ps.actual_second >= 0.0);

        // 2. Preview preempts queued presample jobs, and all presample jobs still complete.
        let mut ps_handles = Vec::new();
        for sec in [0.0, 2.0, 4.0, 5.0] {
            let d = Arc::clone(&decoder);
            let t = token.clone();
            let v = video_str.clone();
            ps_handles.push(thread::spawn(move || {
                let pf = d.presample_keyframe(&t, &v, sec).expect("queued presample");
                assert!(pf.actual_second.is_finite());
            }));
        }
        let preview = decoder
            .preview_frame(&token, &video_str, 5.0)
            .expect("preempting preview_frame");
        assert_channel_dominant(&preview.frame.to_rgba_image(), 160, 90, 2);
        // Seeking twice to the same timestamp must also work reliably.
        let repeat = decoder
            .preview_frame(&token, &video_str, 5.0)
            .expect("repeat preview_frame");
        assert_channel_dominant(&repeat.frame.to_rgba_image(), 160, 90, 2);

        for h in ps_handles {
            h.join().expect("presample join");
        }

        // 3. Cancel mid-flight followed immediately by a new seek on the same file.
        let short_cancel = CancelToken::with_timeout(Duration::from_millis(1));
        let _ = decoder.preview_frame(&short_cancel, &video_str, 1.0);
        let after_cancel = decoder
            .preview_frame(&token, &video_str, 3.0)
            .expect("preview after cancelled seek");
        assert_channel_dominant(&after_cancel.frame.to_rgba_image(), 160, 90, 1);
    }

    #[test]
    fn seek_latches_target_position_across_immediate_polls() {
        let dir = tempfile::tempdir().expect("tempdir");
        let video = dir.path().join("seek-latch.mkv");
        let video_str = video.to_str().unwrap().to_owned();
        run_ffmpeg(&[
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24",
            "-t",
            "6",
            "-c:v",
            "mpeg4",
            "-g",
            "24",
            "-threads",
            "1",
            &video_str,
        ]);

        let mut p = Player::new(true).expect("mpv init");
        p.open(&video_str, 0.0).expect("open video");
        let load_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < load_deadline {
            p.poll().expect("poll load");
            if p.state.loaded && p.state.duration > 4.0 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(p.state.loaded && p.state.duration > 4.0);

        p.seek(4.0).expect("seek 4s");
        assert!(p.state.seeking);
        assert!((p.state.position - 4.0).abs() < 0.01);

        let seek_deadline = Instant::now() + Duration::from_secs(3);
        let mut settled = false;
        while Instant::now() < seek_deadline {
            p.poll().expect("poll during seek");
            assert!(
                p.state.position >= 3.5,
                "position reverted during seek settle: {}",
                p.state.position
            );
            if !p.state.seeking {
                settled = true;
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(settled, "seek did not settle in time");
        assert!(
            (p.state.position - 4.0).abs() <= 0.8,
            "unexpected settled position: {}",
            p.state.position
        );
        p.close();
    }

    fn rgba_luma_stats(img: &RgbaImage) -> (f32, f32, f32) {
        let mut count = 0.0_f64;
        let mut sum = 0.0_f64;
        let mut sum_sq = 0.0_f64;
        let mut dark = 0.0_f64;
        let mut bright = 0.0_f64;
        for px in img.pixels() {
            let y = 0.299 * f64::from(px[0]) + 0.587 * f64::from(px[1]) + 0.114 * f64::from(px[2]);
            sum += y;
            sum_sq += y * y;
            if y < 18.0 {
                dark += 1.0;
            }
            if y > 240.0 {
                bright += 1.0;
            }
            count += 1.0;
        }
        let mean = sum / count;
        let std = (sum_sq / count - mean * mean).max(0.0).sqrt() as f32;
        (std, (dark / count) as f32, (bright / count) as f32)
    }

    #[test]
    fn thumbnail_skips_black_and_white_intros_and_handles_edge_cases() {
        let dir = tempfile::tempdir().expect("tempdir");

        let black_intro = dir.path().join("black-intro.mkv");
        let black_intro_str = black_intro.to_str().unwrap().to_owned();
        run_ffmpeg(&[
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=320x180:r=24:d=2.5",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24:duration=7.5",
            "-filter_complex",
            "[0:v][1:v]concat=n=2:v=1:a=0[v]",
            "-map",
            "[v]",
            "-c:v",
            "mpeg4",
            "-g",
            "250",
            "-threads",
            "1",
            &black_intro_str,
        ]);

        let white_intro = dir.path().join("white-intro.mkv");
        let white_intro_str = white_intro.to_str().unwrap().to_owned();
        run_ffmpeg(&[
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=white:s=320x180:r=24:d=1.5",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24:duration=8.5",
            "-filter_complex",
            "[0:v][1:v]concat=n=2:v=1:a=0[v]",
            "-map",
            "[v]",
            "-c:v",
            "mpeg4",
            "-threads",
            "1",
            &white_intro_str,
        ]);

        let single_frame = dir.path().join("single-frame.mkv");
        let single_frame_str = single_frame.to_str().unwrap().to_owned();
        run_ffmpeg(&[
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24",
            "-vframes",
            "1",
            "-c:v",
            "mpeg4",
            "-threads",
            "1",
            &single_frame_str,
        ]);

        let all_black = dir.path().join("all-black.mkv");
        let all_black_str = all_black.to_str().unwrap().to_owned();
        run_ffmpeg(&[
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=320x180:r=24",
            "-t",
            "2",
            "-c:v",
            "mpeg4",
            "-threads",
            "1",
            &all_black_str,
        ]);

        let decoder = Decoder::new();
        let token = CancelToken::with_timeout(Duration::from_secs(15));

        let black_cover = decoder
            .thumbnail(&token, &black_intro_str)
            .expect("black-intro thumbnail");
        assert_eq!((black_cover.width(), black_cover.height()), (480, 270));
        let (std, dark, bright) = rgba_luma_stats(&black_cover);
        assert!(
            std >= 18.0 && dark <= 0.85 && bright <= 0.85,
            "black-intro cover should skip dark intro: std={std:.1}, dark={dark:.2}, bright={bright:.2}"
        );

        let white_cover = decoder
            .thumbnail(&token, &white_intro_str)
            .expect("white-intro thumbnail");
        assert_eq!((white_cover.width(), white_cover.height()), (480, 270));
        let (std, dark, bright) = rgba_luma_stats(&white_cover);
        assert!(
            std >= 18.0 && dark <= 0.85 && bright <= 0.85,
            "white-intro cover should skip bright intro: std={std:.1}, dark={dark:.2}, bright={bright:.2}"
        );

        let single_cover = decoder
            .thumbnail(&token, &single_frame_str)
            .expect("single-frame thumbnail");
        assert_eq!((single_cover.width(), single_cover.height()), (480, 270));

        let fallback_cover = decoder
            .thumbnail(&token, &all_black_str)
            .expect("all-black thumbnail");
        assert_eq!((fallback_cover.width(), fallback_cover.height()), (480, 270));
    }
}
