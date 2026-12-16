//! Asynchronous actor bridge over `mpv::Player` so neither the NSH engine
//! thread nor the GTK 4 main thread ever blocks on `libmpv` calls or software
//! frame rendering.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use crate::mpv::{Player, State};
pub use crate::mpv::SharedFrame;

#[derive(Clone, Default)]
pub struct PlayerSnapshot {
    pub state: State,
    pub error: Option<String>,
    pub init_error: Option<String>,
    pub seq: u64,
    pub applied_seek_gen: u64,
}

enum PlayerCmd {
    Open {
        path: String,
        position: f64,
        seek_gen: u64,
    },
    Stop {
        seek_gen: u64,
    },
    TogglePlay,
    Seek {
        seconds: f64,
        seek_gen: u64,
    },
    SetVolume(f64),
    CycleMute,
    SetSpeed(f64),
    SetProperty {
        name: String,
        value: String,
    },
    AddSubtitle(String),
    Screenshot {
        path: String,
        reply: mpsc::SyncSender<Result<(), String>>,
    },
    Shutdown,
}

#[derive(Default)]
struct BridgeWake {
    seq: Mutex<u64>,
    cvar: Condvar,
}

impl BridgeWake {
    fn notify(&self) {
        if let Ok(mut g) = self.seq.lock() {
            *g = g.wrapping_add(1);
            self.cvar.notify_all();
        }
    }

    fn snapshot(&self) -> u64 {
        *self.seq.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait_since(&self, seen: u64, timeout: Duration) {
        let g = self.seq.lock().unwrap_or_else(|e| e.into_inner());
        if *g == seen {
            drop(self.cvar.wait_timeout(g, timeout));
        }
    }
}

struct SharedState {
    snapshot: Mutex<PlayerSnapshot>,
    latest_frame: Mutex<Option<SharedFrame>>,
    played_frames: Mutex<VecDeque<(u32, SharedFrame)>>,
    target_size: Mutex<(u32, u32)>,
    frame_listener: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    render_dirty: AtomicBool,
    stopped: AtomicBool,
    seek_gen: AtomicU64,
}

#[derive(Clone)]
pub struct PlayerBridge {
    tx: Option<mpsc::Sender<PlayerCmd>>,
    shared: Arc<SharedState>,
    wake: Arc<BridgeWake>,
    worker: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl PlayerBridge {
    pub fn new(silent: bool, initial_volume: f64, enabled: bool) -> Self {
        let initial_state = State {
            volume: initial_volume.clamp(0.0, 100.0),
            ..Default::default()
        };

        let shared = Arc::new(SharedState {
            snapshot: Mutex::new(PlayerSnapshot {
                state: initial_state,
                error: None,
                init_error: None,
                seq: 0,
                applied_seek_gen: 0,
            }),
            latest_frame: Mutex::new(None),
            played_frames: Mutex::new(VecDeque::with_capacity(64)),
            target_size: Mutex::new((1280, 720)),
            frame_listener: Mutex::new(None),
            render_dirty: AtomicBool::new(false),
            stopped: AtomicBool::new(!enabled),
            seek_gen: AtomicU64::new(0),
        });
        let wake = Arc::new(BridgeWake::default());

        if !enabled {
            return Self {
                tx: None,
                shared,
                wake,
                worker: Arc::new(Mutex::new(None)),
            };
        }

        let (tx, rx) = mpsc::channel();
        let shared_loop = Arc::clone(&shared);
        let wake_loop = Arc::clone(&wake);
        let handle = thread::Builder::new()
            .name("vetra-mpv-player".into())
            .spawn(move || run_player_actor(rx, shared_loop, wake_loop, silent, initial_volume))
            .expect("spawn player thread");

        Self {
            tx: Some(tx),
            shared,
            wake,
            worker: Arc::new(Mutex::new(Some(handle))),
        }
    }

    fn send(&self, cmd: PlayerCmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(cmd);
            self.wake.notify();
        }
    }

    pub fn open(&self, path: impl Into<String>, position: f64) {
        if let Ok(mut frame) = self.shared.latest_frame.lock() {
            *frame = None;
        }
        if let Ok(mut played) = self.shared.played_frames.lock() {
            played.clear();
        }
        let seek_gen = self.shared.seek_gen.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut snap) = self.shared.snapshot.lock() {
            snap.state.seeking = false;
            snap.seq = snap.seq.wrapping_add(1);
        }
        self.notify_frame_listener();
        self.send(PlayerCmd::Open {
            path: path.into(),
            position,
            seek_gen,
        });
    }

    pub fn stop(&self) {
        if let Ok(mut frame) = self.shared.latest_frame.lock() {
            *frame = None;
        }
        if let Ok(mut played) = self.shared.played_frames.lock() {
            played.clear();
        }
        let seek_gen = self.shared.seek_gen.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut snap) = self.shared.snapshot.lock() {
            snap.state.loaded = false;
            snap.state.paused = true;
            snap.state.ended = false;
            snap.state.seeking = false;
            snap.state.position = 0.0;
            snap.state.duration = 0.0;
            snap.state.width = 0;
            snap.state.height = 0;
            snap.state.title.clear();
            snap.state.codec.clear();
            snap.state.tracks.clear();
            snap.seq = snap.seq.wrapping_add(1);
        }
        self.notify_frame_listener();
        self.send(PlayerCmd::Stop { seek_gen });
    }

    pub fn toggle_play(&self) {
        self.send(PlayerCmd::TogglePlay);
    }

    pub fn seek(&self, seconds: f64) {
        if !seconds.is_finite() {
            return;
        }
        let seek_gen = self.shared.seek_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let clamped = if let Ok(mut snap) = self.shared.snapshot.lock() {
            let clamped = if snap.state.duration > 0.0 {
                seconds.clamp(0.0, snap.state.duration)
            } else {
                seconds.max(0.0)
            };
            snap.state.position = clamped;
            snap.state.ended = false;
            snap.state.seeking = true;
            snap.seq = snap.seq.wrapping_add(1);
            clamped
        } else {
            seconds.max(0.0)
        };
        self.send(PlayerCmd::Seek {
            seconds: clamped,
            seek_gen,
        });
    }

    pub fn seek_relative(&self, delta: f64) {
        if !delta.is_finite() {
            return;
        }
        let seek_gen = self.shared.seek_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let clamped = if let Ok(mut snap) = self.shared.snapshot.lock() {
            let raw = (snap.state.position + delta).max(0.0);
            let clamped = if snap.state.duration > 0.0 {
                raw.min(snap.state.duration)
            } else {
                raw
            };
            snap.state.position = clamped;
            snap.state.ended = false;
            snap.state.seeking = true;
            snap.seq = snap.seq.wrapping_add(1);
            clamped
        } else {
            delta.max(0.0)
        };
        self.send(PlayerCmd::Seek {
            seconds: clamped,
            seek_gen,
        });
    }

    pub fn set_volume(&self, volume: f64) {
        let clamped = volume.clamp(0.0, 100.0);
        if let Ok(mut snap) = self.shared.snapshot.lock() {
            snap.state.volume = clamped;
            snap.seq = snap.seq.wrapping_add(1);
        }
        self.send(PlayerCmd::SetVolume(clamped));
    }

    pub fn cycle_mute(&self) {
        self.send(PlayerCmd::CycleMute);
    }

    pub fn set_speed(&self, speed: f64) {
        self.send(PlayerCmd::SetSpeed(speed));
    }

    pub fn set_property(&self, name: impl Into<String>, value: impl Into<String>) {
        self.send(PlayerCmd::SetProperty {
            name: name.into(),
            value: value.into(),
        });
    }

    pub fn add_subtitle(&self, path: impl Into<String>) {
        self.send(PlayerCmd::AddSubtitle(path.into()));
    }

    pub fn screenshot(&self, path: impl Into<String>) -> Result<(), String> {
        let Some(tx) = &self.tx else {
            return Err("播放器未启用".into());
        };
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        tx.send(PlayerCmd::Screenshot {
            path: path.into(),
            reply: reply_tx,
        })
        .map_err(|_| "播放器已关闭".to_owned())?;
        self.wake.notify();
        reply_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "保存截图超时".to_owned())?
    }

    pub fn snapshot(&self) -> PlayerSnapshot {
        self.shared
            .snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn take_error(&self) -> Option<String> {
        let mut g = self
            .shared
            .snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        g.error.take()
    }

    pub fn latest_frame(&self) -> Option<SharedFrame> {
        self.shared
            .latest_frame
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn drain_played_frames(&self) -> Vec<(u32, SharedFrame)> {
        self.shared
            .played_frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }

    pub fn set_target_size(&self, width: u32, height: u32) {
        let clamped = (width.clamp(64, 1920), height.clamp(64, 1080));
        let mut g = self
            .shared
            .target_size
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *g != clamped {
            *g = clamped;
            drop(g);
            self.shared.render_dirty.store(true, Ordering::Release);
            self.wake.notify();
        }
    }

    pub fn set_frame_listener(&self, listener: Option<Box<dyn Fn() + Send + Sync>>) {
        *self
            .shared
            .frame_listener
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = listener;
    }

    fn notify_frame_listener(&self) {
        if let Ok(guard) = self.shared.frame_listener.lock()
            && let Some(cb) = guard.as_ref()
        {
            cb();
        }
    }

    pub fn shutdown(&self) {
        if !self.shared.stopped.swap(true, Ordering::SeqCst) {
            self.send(PlayerCmd::Shutdown);
        }
        if let Ok(mut guard) = self.worker.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
    }
}

pub fn downscale_rgbx_nearest(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    src_stride: usize,
    max_w: u32,
    max_h: u32,
) -> Option<SharedFrame> {
    if src_w == 0 || src_h == 0 || max_w == 0 || max_h == 0 {
        return None;
    }
    let row_bytes = (src_w as usize).checked_mul(4)?;
    if src_stride < row_bytes {
        return None;
    }
    let required = (src_h as usize - 1)
        .checked_mul(src_stride)?
        .checked_add(row_bytes)?;
    if src.len() < required {
        return None;
    }

    let mut dst_w = src_w.min(max_w).max(1);
    let mut dst_h = ((dst_w as u64 * src_h as u64) / src_w as u64).max(1) as u32;
    if dst_h > max_h {
        dst_w = ((dst_w as u64 * max_h as u64) / dst_h.max(1) as u64).max(1) as u32;
        dst_h = max_h.max(1);
    }

    let dst_stride = dst_w as usize * 4;
    let mut dst = vec![0_u8; dst_stride * dst_h as usize];
    for dy in 0..dst_h as usize {
        let sy = (dy as u64 * src_h as u64 / dst_h as u64) as usize;
        let src_row = &src[sy * src_stride..sy * src_stride + row_bytes];
        let dst_row = &mut dst[dy * dst_stride..(dy + 1) * dst_stride];
        for dx in 0..dst_w as usize {
            let sx = (dx as u64 * src_w as u64 / dst_w as u64) as usize;
            dst_row[dx * 4..dx * 4 + 4].copy_from_slice(&src_row[sx * 4..sx * 4 + 4]);
        }
    }

    Some(SharedFrame {
        seq: 0,
        width: dst_w,
        height: dst_h,
        stride: dst_stride,
        bytes: Arc::new(dst),
    })
}

struct PreviewSurfaceShared {
    latest_frame: Mutex<Option<SharedFrame>>,
    next_seq: AtomicU64,
    frame_listener: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

/// Bridge feeding raw RGBX preview frames to the native GTK 4 preview picture.
#[derive(Clone)]
pub struct PreviewSurfaceBridge {
    shared: Arc<PreviewSurfaceShared>,
}

impl Default for PreviewSurfaceBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewSurfaceBridge {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(PreviewSurfaceShared {
                latest_frame: Mutex::new(None),
                next_seq: AtomicU64::new(0),
                frame_listener: Mutex::new(None),
            }),
        }
    }

    pub fn set_frame(&self, frame: Option<SharedFrame>) {
        let next = frame.map(|mut f| {
            f.seq = self.shared.next_seq.fetch_add(1, Ordering::Relaxed) + 1;
            f
        });
        *self
            .shared
            .latest_frame
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = next;
        if let Ok(guard) = self.shared.frame_listener.lock()
            && let Some(cb) = guard.as_ref()
        {
            cb();
        }
    }

    pub fn latest_frame(&self) -> Option<SharedFrame> {
        self.shared
            .latest_frame
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_frame_listener(&self, listener: Option<Box<dyn Fn() + Send + Sync>>) {
        *self
            .shared
            .frame_listener
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = listener;
    }
}

static GLOBAL_PREVIEW_BRIDGE: OnceLock<Mutex<Option<PreviewSurfaceBridge>>> = OnceLock::new();

pub fn set_active_preview_bridge(bridge: Option<PreviewSurfaceBridge>) {
    let slot = GLOBAL_PREVIEW_BRIDGE.get_or_init(|| Mutex::new(None));
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = bridge;
}

pub fn active_preview_bridge() -> Option<PreviewSurfaceBridge> {
    let slot = GLOBAL_PREVIEW_BRIDGE.get()?;
    slot.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

static GLOBAL_BRIDGE: std::sync::OnceLock<Mutex<Option<PlayerBridge>>> = std::sync::OnceLock::new();

pub fn set_active_bridge(bridge: Option<PlayerBridge>) {
    let slot = GLOBAL_BRIDGE.get_or_init(|| Mutex::new(None));
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = bridge;
}

pub fn active_bridge() -> Option<PlayerBridge> {
    let slot = GLOBAL_BRIDGE.get()?;
    slot.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub(crate) fn cover_render_size(src_w: u32, src_h: u32, view_w: u32, view_h: u32) -> (u32, u32) {
    const MIN_DIM: u32 = 16;
    const MAX_W: u32 = 1920;
    const MAX_H: u32 = 1080;

    if src_w == 0 || src_h == 0 {
        return (MIN_DIM, MIN_DIM);
    }

    let sw = src_w as f64;
    let sh = src_h as f64;
    let cover_scale = (view_w as f64 / sw).max(view_h as f64 / sh);
    let max_scale = (MAX_W as f64 / sw).min(MAX_H as f64 / sh).min(1.0);
    let scale = cover_scale.min(max_scale);

    let w = ((sw * scale).round() as u32).clamp(MIN_DIM, MAX_W);
    let h = ((sh * scale).round() as u32).clamp(MIN_DIM, MAX_H);
    (w, h)
}

fn run_player_actor(
    rx: mpsc::Receiver<PlayerCmd>,
    shared: Arc<SharedState>,
    wake: Arc<BridgeWake>,
    silent: bool,
    initial_volume: f64,
) {
    let mut player = match Player::new(silent) {
        Ok(p) => p,
        Err(err) => {
            if let Ok(mut snap) = shared.snapshot.lock() {
                snap.init_error = Some(err.clone());
                snap.error = Some(err);
                snap.seq = snap.seq.wrapping_add(1);
            }
            return;
        }
    };

    let _ = player.set("volume", &format!("{:.0}", initial_volume.clamp(0.0, 100.0)));
    player.state.volume = initial_volume.clamp(0.0, 100.0);

    let wake_ev = Arc::clone(&wake);
    player.set_wakeup_callback(move || wake_ev.notify());

    let wake_render = Arc::clone(&wake);
    let shared_render = Arc::clone(&shared);
    player.set_render_wakeup_callback(move || {
        shared_render.render_dirty.store(true, Ordering::Release);
        wake_render.notify();
    });

    let mut frame_seq = 0_u64;
    let mut last_captured_sec: Option<u32> = None;
    let mut applied_seek_gen = 0_u64;
    let mut pending_seek: Option<(f64, u64)> = None;

    let record_err = |shared: &SharedState, res: Result<(), String>| {
        if let Err(err) = res
            && let Ok(mut snap) = shared.snapshot.lock()
        {
            snap.error = Some(err);
            snap.seq = snap.seq.wrapping_add(1);
        }
    };

    let flush_pending_seek = |player: &mut Player,
                              shared: &SharedState,
                              pending_seek: &mut Option<(f64, u64)>,
                              applied_seek_gen: &mut u64| {
        if let Some((sec, seek_gen)) = pending_seek.take() {
            *applied_seek_gen = (*applied_seek_gen).max(seek_gen);
            record_err(shared, player.seek(sec));
        }
    };

    while !shared.stopped.load(Ordering::SeqCst) {
        let seen = wake.snapshot();

        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                PlayerCmd::Open {
                    path,
                    position,
                    seek_gen,
                } => {
                    pending_seek = None;
                    applied_seek_gen = applied_seek_gen.max(seek_gen);
                    if let Ok(mut played) = shared.played_frames.lock() {
                        played.clear();
                    }
                    last_captured_sec = None;
                    let res = player.open(&path, position);
                    record_err(&shared, res);
                }
                PlayerCmd::Stop { seek_gen } => {
                    pending_seek = None;
                    applied_seek_gen = applied_seek_gen.max(seek_gen);
                    player.clear_pending_seek();
                    if let Ok(mut played) = shared.played_frames.lock() {
                        played.clear();
                    }
                    last_captured_sec = None;
                    let res = player.command(&["stop"]);
                    player.state.loaded = false;
                    player.state.paused = true;
                    player.state.ended = false;
                    player.state.position = 0.0;
                    player.state.duration = 0.0;
                    player.state.width = 0;
                    player.state.height = 0;
                    player.state.title.clear();
                    player.state.codec.clear();
                    player.state.tracks.clear();
                    record_err(&shared, res);
                }
                PlayerCmd::TogglePlay => {
                    flush_pending_seek(
                        &mut player,
                        &shared,
                        &mut pending_seek,
                        &mut applied_seek_gen,
                    );
                    let res = if player.state.ended {
                        player.seek(0.0).and_then(|()| player.set("pause", "no"))
                    } else {
                        player.command(&["cycle", "pause"])
                    };
                    record_err(&shared, res);
                }
                PlayerCmd::Seek { seconds, seek_gen } => {
                    pending_seek = Some((seconds, seek_gen));
                }
                PlayerCmd::SetVolume(vol) => {
                    let text = format!("{:.0}", vol.clamp(0.0, 100.0));
                    let res = player.set("volume", &text);
                    if res.is_ok() {
                        player.state.volume = vol.clamp(0.0, 100.0);
                    }
                    record_err(&shared, res);
                }
                PlayerCmd::CycleMute => {
                    record_err(&shared, player.command(&["cycle", "mute"]));
                }
                PlayerCmd::SetSpeed(speed) => {
                    let text = format!("{speed}");
                    record_err(&shared, player.set("speed", &text));
                }
                PlayerCmd::SetProperty { name, value } => {
                    record_err(&shared, player.set(&name, &value));
                }
                PlayerCmd::AddSubtitle(path) => {
                    record_err(&shared, player.add_subtitle(&path));
                }
                PlayerCmd::Screenshot { path, reply } => {
                    flush_pending_seek(
                        &mut player,
                        &shared,
                        &mut pending_seek,
                        &mut applied_seek_gen,
                    );
                    let res = player.command(&["screenshot-to-file", &path, "subtitles"]);
                    let _ = reply.send(res);
                }
                PlayerCmd::Shutdown => {
                    player.close();
                    return;
                }
            }
        }

        flush_pending_seek(
            &mut player,
            &shared,
            &mut pending_seek,
            &mut applied_seek_gen,
        );

        let poll_res = player.poll();
        {
            let latest_gen = shared.seek_gen.load(Ordering::Acquire);
            let mut snap = shared.snapshot.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(err) = poll_res {
                snap.error = Some(err);
                snap.seq = snap.seq.wrapping_add(1);
            }
            let mut next_state = player.state.clone();
            if applied_seek_gen < latest_gen {
                next_state.position = snap.state.position;
                next_state.ended = false;
                next_state.seeking = true;
            }
            if snap.state != next_state || snap.applied_seek_gen != applied_seek_gen {
                snap.state = next_state;
                snap.applied_seek_gen = applied_seek_gen;
                snap.seq = snap.seq.wrapping_add(1);
            }
        }

        if player.state.loaded && player.state.width > 0 && player.state.height > 0 {
            let (view_w, view_h) = *shared.target_size.lock().unwrap_or_else(|e| e.into_inner());
            let (w, h) = cover_render_size(
                player.state.width as u32,
                player.state.height as u32,
                view_w,
                view_h,
            );

            let duration = player.state.duration;
            let position = player.state.position;
            let seeking = player.state.seeking;
            let was_dirty = shared.render_dirty.swap(false, Ordering::AcqRel);
            let _ = was_dirty;
            match player.frame_rgbx(w, h) {
                Ok(Some(buf)) => {
                    frame_seq = frame_seq.wrapping_add(1);
                    let sf = SharedFrame {
                        seq: frame_seq,
                        width: buf.width,
                        height: buf.height,
                        stride: buf.stride,
                        bytes: Arc::new(buf.bytes().to_vec()),
                    };
                    *shared
                        .latest_frame
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(sf);
                    if let Ok(guard) = shared.frame_listener.lock()
                        && let Some(cb) = guard.as_ref()
                    {
                        cb();
                    }
                    if duration > 0.0
                        && position.is_finite()
                        && position >= 0.0
                        && !seeking
                    {
                        let max_sec = (duration as u32).saturating_sub(1);
                        let sec = (position as u32).min(max_sec);
                        if last_captured_sec != Some(sec)
                            && let Some(preview_frame) = downscale_rgbx_nearest(
                                buf.bytes(),
                                buf.width,
                                buf.height,
                                buf.stride,
                                320,
                                180,
                            )
                        {
                            last_captured_sec = Some(sec);
                            let mut played = shared
                                .played_frames
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            if played.len() >= 64 {
                                played.pop_front();
                            }
                            played.push_back((sec, preview_frame));
                        }
                    }
                }
                Ok(None) => {}
                Err(err) => record_err(&shared, Err(err)),
            }
        }

        let wait_dur = if player.state.loaded && !player.state.paused && !player.state.ended {
            Duration::from_millis(30)
        } else {
            Duration::from_millis(200)
        };
        wake.wait_since(seen, wait_dur);
    }

    player.close();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_rgbx_pattern(w: u32, h: u32, stride: usize, rgba: [u8; 4]) -> Vec<u8> {
        let mut buf = vec![0_u8; stride * h as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let off = y * stride + x * 4;
                buf[off..off + 4].copy_from_slice(&rgba);
            }
        }
        buf
    }

    #[test]
    fn downscale_rgbx_nearest_scales_aspect_and_validates_inputs() {
        // Landscape 1280x720 with padded stride -> 320x180
        let stride_1280 = 1280 * 4 + 64;
        let mut src = make_rgbx_pattern(1280, 720, stride_1280, [10, 220, 30, 0]);
        // Paint bottom-right quadrant blue to verify spatial sampling
        for y in 360..720_usize {
            for x in 640..1280_usize {
                let off = y * stride_1280 + x * 4;
                src[off..off + 4].copy_from_slice(&[20, 30, 240, 0]);
            }
        }
        let landscape = downscale_rgbx_nearest(&src, 1280, 720, stride_1280, 320, 180)
            .expect("landscape downscale");
        assert_eq!((landscape.width, landscape.height), (320, 180));
        assert_eq!(landscape.stride, 320 * 4);
        assert_eq!(landscape.bytes.len(), 320 * 180 * 4);
        assert_eq!(&landscape.bytes[0..4], &[10, 220, 30, 0]);
        let br_off = 179 * landscape.stride + 319 * 4;
        assert_eq!(&landscape.bytes[br_off..br_off + 4], &[20, 30, 240, 0]);

        // Portrait 160x240 -> 120x180
        let portrait_src = make_rgbx_pattern(160, 240, 160 * 4, [200, 40, 50, 0]);
        let portrait = downscale_rgbx_nearest(&portrait_src, 160, 240, 160 * 4, 320, 180)
            .expect("portrait downscale");
        assert_eq!((portrait.width, portrait.height), (120, 180));
        assert_eq!(portrait.stride, 120 * 4);
        assert_eq!(&portrait.bytes[0..4], &[200, 40, 50, 0]);

        // Smaller than max: preserve exact dimensions without upscaling
        let small_src = make_rgbx_pattern(100, 50, 100 * 4, [1, 2, 3, 0]);
        let small =
            downscale_rgbx_nearest(&small_src, 100, 50, 100 * 4, 320, 180).expect("small");
        assert_eq!((small.width, small.height), (100, 50));

        // Invalid buffers & zero bounds
        assert!(downscale_rgbx_nearest(&small_src, 0, 50, 400, 320, 180).is_none());
        assert!(downscale_rgbx_nearest(&small_src, 100, 0, 400, 320, 180).is_none());
        assert!(downscale_rgbx_nearest(&small_src, 100, 50, 400, 0, 180).is_none());
        assert!(downscale_rgbx_nearest(&small_src, 100, 50, 396, 320, 180).is_none());
        assert!(downscale_rgbx_nearest(&small_src[..100], 100, 50, 400, 320, 180).is_none());
    }

    #[test]
    fn preview_surface_bridge_assigns_monotonic_seq_and_notifies() {
        use std::sync::atomic::AtomicUsize;

        let bridge = PreviewSurfaceBridge::new();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = Arc::clone(&hits);
        bridge.set_frame_listener(Some(Box::new(move || {
            hits_cb.fetch_add(1, Ordering::SeqCst);
        })));

        let f1 = SharedFrame {
            seq: 0,
            width: 2,
            height: 2,
            stride: 8,
            bytes: Arc::new(vec![255; 16]),
        };
        bridge.set_frame(Some(f1.clone()));
        assert_eq!(bridge.latest_frame().unwrap().seq, 1);

        bridge.set_frame(Some(f1));
        assert_eq!(bridge.latest_frame().unwrap().seq, 2);

        bridge.set_frame(None);
        assert!(bridge.latest_frame().is_none());
        assert_eq!(hits.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn seek_coalesces_and_never_reverts_snapshot_position() {
        use std::{process::Command, time::Instant};

        let dir = tempfile::tempdir().expect("tempdir");
        let video = dir.path().join("bridge-seek.mkv");
        let video_str = video.to_str().expect("utf8").to_owned();
        let out = Command::new("ffmpeg")
            .args([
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
            ])
            .output()
            .expect("ffmpeg must be installed");
        assert!(
            out.status.success(),
            "ffmpeg failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        let bridge = PlayerBridge::new(true, 80.0, true);
        bridge.open(video_str, 0.0);

        let load_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < load_deadline {
            let snap = bridge.snapshot();
            if snap.state.loaded && snap.state.duration > 4.0 {
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert!(bridge.snapshot().state.loaded);

        bridge.seek(1.5);
        bridge.seek(2.5);
        bridge.seek(4.0);

        let immediate = bridge.snapshot();
        assert!(immediate.state.seeking);
        assert!((immediate.state.position - 4.0).abs() < 0.01);

        let seek_deadline = Instant::now() + Duration::from_secs(3);
        let mut settled = false;
        while Instant::now() < seek_deadline {
            let snap = bridge.snapshot();
            assert!(
                snap.state.position >= 3.5,
                "snapshot position bounced back: {} (seeking={}, gen={})",
                snap.state.position,
                snap.state.seeking,
                snap.applied_seek_gen
            );
            if !snap.state.seeking && snap.applied_seek_gen >= 3 {
                settled = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(settled, "coalesced seek did not settle in time");
        let final_pos = bridge.snapshot().state.position;
        assert!(
            (final_pos - 4.0).abs() <= 0.8,
            "unexpected final position: {final_pos}"
        );
        bridge.shutdown();
    }

    #[test]
    fn cover_render_size_preserves_aspect_covers_viewport_and_bounds() {
        assert_eq!(cover_render_size(720, 528, 1280, 720), (720, 528));
        assert_eq!(cover_render_size(640, 480, 1280, 720), (640, 480));
        assert_eq!(cover_render_size(1920, 1080, 900, 900), (1600, 900));
        assert_eq!(cover_render_size(3840, 2160, 1280, 720), (1280, 720));
        assert_eq!(cover_render_size(3840, 2160, 2560, 1440), (1920, 1080));
        assert_eq!(cover_render_size(0, 1080, 1280, 720), (16, 16));
        assert_eq!(cover_render_size(1920, 0, 1280, 720), (16, 16));
        assert_eq!(cover_render_size(1920, 1080, 0, 0), (16, 16));
        assert_eq!(cover_render_size(8, 8, 1280, 720), (16, 16));
        let (sw, sh) = cover_render_size(1920, 1080, 10, 10);
        assert!(sw >= 16 && sh >= 16 && sw <= 1920 && sh <= 1080);
    }
}
