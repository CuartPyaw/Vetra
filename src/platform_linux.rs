//! Linux GTK 4 native video surface (`vetra.video`) and offscreen screenshot
//! hook (`OMARCHY_LOOK_SCREENSHOT`) for visual verification.

#![cfg(target_os = "linux")]

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use nsh_core::JsonValue;
use nsh_platform_linux::{
    ComponentContext, Components, NativeComponent,
    gtk4::{self as gtk, gdk, glib, prelude::*},
};

use crate::player_bridge::{
    SharedFrame, active_bridge, active_preview_bridge,
};

struct ArcBytes(Arc<Vec<u8>>);

impl AsRef<[u8]> for ArcBytes {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

struct ActivePictureSlot {
    id: u64,
    picture: glib::WeakRef<gtk::Picture>,
    last_seq: u64,
}

thread_local! {
    static MAIN_THREAD_PICTURE: RefCell<Option<ActivePictureSlot>> = const { RefCell::new(None) };
    static MAIN_THREAD_PREVIEW_PICTURE: RefCell<Option<ActivePictureSlot>> = const { RefCell::new(None) };
}

static NEXT_SURFACE_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_PREVIEW_SURFACE_ID: AtomicU64 = AtomicU64::new(1);

fn new_passive_picture(fit: gtk::ContentFit) -> gtk::Picture {
    let picture = gtk::Picture::new();
    picture.set_can_shrink(true);
    picture.set_content_fit(fit);
    picture.set_hexpand(true);
    picture.set_vexpand(true);
    // Let clicks, double-clicks, hover, and file drops reach the enclosing NSH View.
    picture.set_can_target(false);
    picture
}

fn sync_picture_slot(
    slot_cell: &RefCell<Option<ActivePictureSlot>>,
    expected_id: u64,
    fetch_frame: impl FnOnce(&gtk::Picture) -> Option<SharedFrame>,
) {
    let mut borrow = slot_cell.borrow_mut();
    let Some(slot) = borrow.as_mut() else {
        return;
    };
    if slot.id != expected_id {
        return;
    }
    let Some(pic) = slot.picture.upgrade() else {
        *borrow = None;
        return;
    };
    match fetch_frame(&pic) {
        Some(frame) => {
            if slot.last_seq != frame.seq {
                slot.last_seq = frame.seq;
                apply_frame(&pic, frame);
            }
        }
        None => {
            if slot.last_seq != 0 {
                slot.last_seq = 0;
                pic.set_paintable(gdk::Paintable::NONE);
            }
        }
    }
}

fn sync_main_thread_picture(expected_id: u64) {
    MAIN_THREAD_PICTURE.with(|slot_cell| {
        sync_picture_slot(slot_cell, expected_id, |pic| {
            let bridge = active_bridge()?;
            let scale = pic.scale_factor().max(1) as u32;
            let w = (pic.width().max(0) as u32) * scale;
            let h = (pic.height().max(0) as u32) * scale;
            if w >= 64 && h >= 64 {
                bridge.set_target_size(w, h);
            }
            bridge.latest_frame()
        });
    });
}

fn sync_main_thread_preview_picture(expected_id: u64) {
    MAIN_THREAD_PREVIEW_PICTURE.with(|slot_cell| {
        sync_picture_slot(slot_cell, expected_id, |_pic| {
            let bridge = active_preview_bridge()?;
            bridge.latest_frame()
        });
    });
}

struct GtkVideoSurface {
    id: u64,
    picture: gtk::Picture,
}

impl GtkVideoSurface {
    fn new(_context: ComponentContext) -> Self {
        let picture = new_passive_picture(gtk::ContentFit::Cover);

        let id = NEXT_SURFACE_ID.fetch_add(1, Ordering::Relaxed);
        MAIN_THREAD_PICTURE.with(|slot| {
            *slot.borrow_mut() = Some(ActivePictureSlot {
                id,
                picture: picture.downgrade(),
                last_seq: 0,
            });
        });

        sync_main_thread_picture(id);

        if let Some(bridge) = active_bridge() {
            bridge.set_frame_listener(Some(Box::new(move || {
                glib::MainContext::default().invoke(move || {
                    sync_main_thread_picture(id);
                });
            })));
        }

        Self { id, picture }
    }
}

struct GtkPreviewSurface {
    id: u64,
    picture: gtk::Picture,
}

impl GtkPreviewSurface {
    fn new(_context: ComponentContext) -> Self {
        let picture = new_passive_picture(gtk::ContentFit::Contain);

        let id = NEXT_PREVIEW_SURFACE_ID.fetch_add(1, Ordering::Relaxed);
        MAIN_THREAD_PREVIEW_PICTURE.with(|slot| {
            *slot.borrow_mut() = Some(ActivePictureSlot {
                id,
                picture: picture.downgrade(),
                last_seq: 0,
            });
        });

        sync_main_thread_preview_picture(id);

        if let Some(bridge) = active_preview_bridge() {
            bridge.set_frame_listener(Some(Box::new(move || {
                glib::MainContext::default().invoke(move || {
                    sync_main_thread_preview_picture(id);
                });
            })));
        }

        Self { id, picture }
    }
}

fn apply_frame(picture: &gtk::Picture, frame: SharedFrame) {
    let bytes = glib::Bytes::from_owned(ArcBytes(frame.bytes));
    let texture = gdk::MemoryTexture::new(
        frame.width as i32,
        frame.height as i32,
        gdk::MemoryFormat::R8g8b8x8,
        &bytes,
        frame.stride,
    );
    picture.set_paintable(Some(&texture));
}

impl NativeComponent for GtkVideoSurface {
    fn widget(&self) -> gtk::Widget {
        self.picture.clone().upcast()
    }

    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        if name == "active" && value.and_then(JsonValue::as_bool) == Some(false) {
            self.picture.set_paintable(gdk::Paintable::NONE);
            MAIN_THREAD_PICTURE.with(|slot| {
                if let Some(s) = slot.borrow_mut().as_mut()
                    && s.id == self.id
                {
                    s.last_seq = 0;
                }
            });
        }
    }
}

impl Drop for GtkVideoSurface {
    fn drop(&mut self) {
        let id = self.id;
        MAIN_THREAD_PICTURE.with(|slot| {
            let mut borrow = slot.borrow_mut();
            if borrow.as_ref().is_some_and(|s| s.id == id) {
                *borrow = None;
            }
        });
    }
}

impl NativeComponent for GtkPreviewSurface {
    fn widget(&self) -> gtk::Widget {
        self.picture.clone().upcast()
    }

    fn set_prop(&mut self, _name: &str, _value: Option<&JsonValue>) {}
}

impl Drop for GtkPreviewSurface {
    fn drop(&mut self) {
        let id = self.id;
        let cleared = MAIN_THREAD_PREVIEW_PICTURE.with(|slot| {
            let mut borrow = slot.borrow_mut();
            if borrow.as_ref().is_some_and(|s| s.id == id) {
                *borrow = None;
                true
            } else {
                false
            }
        });
        if cleared && let Some(bridge) = active_preview_bridge() {
            bridge.set_frame_listener(None);
        }
    }
}

pub fn register_components(components: &Components) {
    components.register(
        "vetra.video",
        Rc::new(|context: ComponentContext| -> Box<dyn NativeComponent> {
            Box::new(GtkVideoSurface::new(context))
        }),
    );
    components.register(
        "vetra.preview",
        Rc::new(|context: ComponentContext| -> Box<dyn NativeComponent> {
            Box::new(GtkPreviewSurface::new(context))
        }),
    );
}

/// If `VETRA_SCREENSHOT_OUT` (or `OMARCHY_LOOK_SCREENSHOT`) is set, captures the
/// active GTK window to a PNG after `VETRA_SCREENSHOT_DELAY_MS` (default 900ms)
/// and closes the window cleanly for automated visual verification.
pub fn install_screenshot_hook_if_requested() {
    let out_path = std::env::var("VETRA_SCREENSHOT_OUT")
        .ok()
        .or_else(|| std::env::var("OMARCHY_LOOK_SCREENSHOT").ok())
        .filter(|s| !s.trim().is_empty());
    let Some(out_path) = out_path else {
        return;
    };
    let delay_ms: u64 = std::env::var("VETRA_SCREENSHOT_DELAY_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(900);

    glib::timeout_add_local_once(Duration::from_millis(delay_ms), move || {
        let windows = gtk::Window::toplevels();
        for i in 0..windows.n_items() {
            let Some(win) = windows.item(i).and_downcast::<gtk::Window>() else {
                continue;
            };
            if !win.is_visible() {
                continue;
            }
            let paintable = gtk::WidgetPaintable::new(Some(&win));
            let w = win.width().max(paintable.intrinsic_width()).max(1) as f32;
            let h = win.height().max(paintable.intrinsic_height()).max(1) as f32;
            let snapshot = gtk::Snapshot::new();
            paintable.snapshot(&snapshot, w as f64, h as f64);
            if let Some(node) = snapshot.to_node() {
                let renderer = gtk::gsk::CairoRenderer::new();
                if renderer.realize(gdk::Surface::NONE).is_ok() {
                    let rect = gtk::graphene::Rect::new(0.0, 0.0, w, h);
                    let texture = renderer.render_texture(&node, Some(&rect));
                    if let Err(err) = texture.save_to_png(&out_path) {
                        eprintln!("failed to save screenshot to {out_path}: {err}");
                    } else {
                        println!("{out_path}");
                    }
                    renderer.unrealize();
                }
            }
            win.close();
            return;
        }
        std::process::exit(1);
    });
}
