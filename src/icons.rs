//! Crisp Lucide-compatible media, playback, and settings SVG glyphs drawn with
//! `currentColor` for Vetra's dual-mode Apple Liquid Glass interface.

use std::{cell::RefCell, rc::Rc, time::Duration};

use crate::ui;
use nsh_core::{
    element::{ImageSrc, Svg},
    prelude::*,
};
use nsh_omarchy::tokens;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaGlyph {
    Play,
    Pause,
    SkipBack,
    SkipForward,
    Rewind10,
    Forward10,
    Volume,
    Mute,
    Subtitles,
    Camera,
    Repeat,
    Maximize,
    Minimize,
    WindowMin,
    Film,
    FolderPlus,
    History,
    Queue,
    Sun,
    Moon,
    Monitor,
    RefreshCw,
    Trash2,
    RotateCcw,
    Keyboard,
    Sliders,
}

impl MediaGlyph {
    fn body(self) -> &'static str {
        match self {
            Self::Play => r#"<polygon points="6 3 20 12 6 21 6 3" fill="currentColor" stroke="none"/>"#,
            Self::Pause => {
                r#"<rect x="6" y="4" width="4" height="16" rx="1" fill="currentColor" stroke="none"/><rect x="14" y="4" width="4" height="16" rx="1" fill="currentColor" stroke="none"/>"#
            }
            Self::SkipBack => r#"<polygon points="19 20 9 12 19 4 19 20"/><line x1="5" x2="5" y1="19" y2="5"/>"#,
            Self::SkipForward => {
                r#"<polygon points="5 4 15 12 5 20 5 4"/><line x1="19" x2="19" y1="5" y2="19"/>"#
            }
            Self::Rewind10 => {
                r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>"#
            }
            Self::Forward10 => {
                r#"<path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>"#
            }
            Self::Volume => {
                r#"<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/><path d="M19.07 4.93a10 10 0 0 1 0 14.14"/>"#
            }
            Self::Mute => {
                r#"<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><line x1="22" x2="16" y1="9" y2="15"/><line x1="16" x2="22" y1="9" y2="15"/>"#
            }
            Self::Subtitles => {
                r#"<rect width="18" height="14" x="3" y="5" rx="2"/><path d="M7 15h4M15 15h2M7 11h2M13 11h4"/>"#
            }
            Self::Camera => {
                r#"<path d="M14.5 4h-5L7 7H4a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-3l-2.5-3z"/><circle cx="12" cy="13" r="3"/>"#
            }
            Self::Repeat => {
                r#"<path d="m17 2 4 4-4 4"/><path d="M3 11v-1a4 4 0 0 1 4-4h14"/><path d="m7 22-4-4 4-4"/><path d="M21 13v1a4 4 0 0 1-4 4H3"/>"#
            }
            Self::Maximize => {
                r#"<path d="M8 3H5a2 2 0 0 0-2 2v3"/><path d="M21 8V5a2 2 0 0 0-2-2h-3"/><path d="M3 16v3a2 2 0 0 0 2 2h3"/><path d="M16 21h3a2 2 0 0 0 2-2v-3"/>"#
            }
            Self::Minimize => {
                r#"<path d="M8 3v3a2 2 0 0 1-2 2H3"/><path d="M21 8h-3a2 2 0 0 1-2-2V3"/><path d="M3 16h3a2 2 0 0 1 2 2v3"/><path d="M16 21v-3a2 2 0 0 1 2-2h3"/>"#
            }
            Self::WindowMin => r#"<line x1="5" x2="19" y1="12" y2="12"/>"#,
            Self::Film => {
                r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M7 3v18M17 3v18M3 7.5h4M3 12h18M3 16.5h4M17 7.5h4M17 16.5h4"/>"#
            }
            Self::FolderPlus => {
                r#"<path d="M12 10v6"/><path d="M9 13h6"/><path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#
            }
            Self::History => {
                r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l4 2"/>"#
            }
            Self::Queue => {
                r#"<path d="M16 6H3"/><path d="M11 12H3"/><path d="M11 18H3"/><polygon points="15 12 21 15.5 15 19 15 12"/>"#
            }
            Self::Sun => {
                r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2"/><path d="M12 20v2"/><path d="m4.93 4.93 1.41 1.41"/><path d="m17.66 17.66 1.41 1.41"/><path d="M2 12h2"/><path d="M20 12h2"/><path d="m6.34 17.66-1.41 1.41"/><path d="m19.07 4.93-1.41 1.41"/>"#
            }
            Self::Moon => r#"<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/>"#,
            Self::Monitor => {
                r#"<rect width="20" height="14" x="2" y="3" rx="2"/><line x1="8" x2="16" y1="21" y2="21"/><line x1="12" x2="12" y1="17" y2="21"/>"#
            }
            Self::RefreshCw => {
                r#"<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>"#
            }
            Self::Trash2 => {
                r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/><line x1="10" x2="10" y1="11" y2="17"/><line x1="14" x2="14" y1="11" y2="17"/>"#
            }
            Self::RotateCcw => {
                r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>"#
            }
            Self::Keyboard => {
                r#"<path d="M10 8h.01"/><path d="M12 12h.01"/><path d="M14 8h.01"/><path d="M16 12h.01"/><path d="M18 8h.01"/><path d="M6 8h.01"/><path d="M7 16h10"/><path d="M8 12h.01"/><rect width="20" height="16" x="2" y="4" rx="2"/>"#
            }
            Self::Sliders => {
                r#"<line x1="21" x2="14" y1="4" y2="4"/><line x1="10" x2="3" y1="4" y2="4"/><line x1="21" x2="12" y1="12" y2="12"/><line x1="8" x2="3" y1="12" y2="12"/><line x1="21" x2="16" y1="20" y2="20"/><line x1="12" x2="3" y1="20" y2="20"/><line x1="14" x2="14" y1="2" y2="6"/><line x1="8" x2="8" y1="10" y2="14"/><line x1="16" x2="16" y1="18" y2="22"/>"#
            }
        }
    }

    pub fn svg_markup(self) -> String {
        format!(
            concat!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" "#,
                r#"fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" "#,
                r#"stroke-linejoin="round">{}</svg>"#
            ),
            self.body()
        )
    }
}

pub const BRAND_LOGO_SVG: &str = include_str!("../resources/vetra.svg");

pub fn brand_logo_svg(size_pt: f32) -> Svg {
    svg(ImageSrc::svg_markup(BRAND_LOGO_SVG))
        .size(px(size_pt))
        .flex_shrink_0()
        .accessibility_elements_hidden(true)
}

pub fn media_svg(glyph: MediaGlyph, size_pt: f32) -> Svg {
    svg(ImageSrc::svg_markup(&glyph.svg_markup()))
        .size(px(size_pt))
        .flex_shrink_0()
        .accessibility_elements_hidden(true)
}

/// Rounded Liquid Glass ghost icon button with monochrome white (dark mode)
/// / black (light mode) glyphs, accessible label, focus ring, and subtle
/// monochrome hover/active states.
pub fn glyph_button(
    glyph: impl Fn() -> MediaGlyph + 'static,
    label: impl Into<SharedString>,
    active_tint: impl Fn() -> bool + 'static,
    disabled: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> View {
    let label = label.into();
    let active = computed(active_tint);
    view()
        .size(px(tokens::CONTROL_MD))
        .items_center()
        .justify_center()
        .rounded(px(ui::RADIUS_FULL))
        .border(px(tokens::BORDER))
        .border_color(move || {
            if active.get() {
                ui::control_active_border()
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .bg(move || {
            if active.get() {
                ui::control_active_bg()
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .cursor_pointer()
        .transition()
        .style_with(move |s| ui::apply_spring_ease(s, ui::spring_snappy()))
        .focus_visible(|s| s.border_color(tokens::focus_border))
        .hover(|s| {
            s.bg(ui::control_hover_bg())
                .border_color(ui::control_hover_border())
                .scale(1.06)
        })
        .active(|s| s.bg(ui::control_pressed_bg()).scale(0.92))
        .disabled_style(|s| s.opacity(0.38))
        .disabled(disabled)
        .accessible(true)
        .role(AccessibilityRole::Button)
        .label(label)
        .on_press(move |_: &PressEvent| on_press())
        .child(
            view()
                .text_color(ui::control_fg())
                .child(dynamic(move || media_svg(glyph(), 15.0))),
        )
}

/// Primary transparent monochrome glyph button for the main Play/Pause
/// transport action: crisp white glyph in dark mode, black in light mode,
/// with no solid background disc at rest. Pulses with the same tactile press
/// scale and translucent highlight whenever `pulse_tick` increments (e.g. `Space` / `K`).
pub fn primary_glyph_button(
    glyph: impl Fn() -> MediaGlyph + 'static,
    label: impl Fn() -> SharedString + 'static,
    disabled: impl Fn() -> bool + 'static,
    pulse_tick: Signal<u64>,
    on_press: impl Fn() + 'static,
) -> View {
    let press_motion = motion();
    let pressed_flash = signal(false);
    let last_tick = Rc::new(RefCell::new(untracked(|| pulse_tick.get())));
    let flash_timer: Rc<RefCell<Option<Spawned<()>>>> = Rc::new(RefCell::new(None));

    let trigger_press_pulse = {
        let flash_timer = Rc::clone(&flash_timer);
        move || {
            untracked(|| {
                if let Some(prev) = flash_timer.borrow_mut().take() {
                    prev.cancel();
                }
                pressed_flash.set(true);
                let timer_slot = Rc::clone(&flash_timer);
                let handle = set_timeout(Duration::from_millis(120), move || {
                    *timer_slot.borrow_mut() = None;
                    pressed_flash.set(false);
                });
                *flash_timer.borrow_mut() = Some(handle);
                if !reduce_motion() {
                    press_motion.stop();
                    let _ = press_motion.play(ui::play_toggle_press_spec());
                }
            });
        }
    };

    {
        let last_tick = Rc::clone(&last_tick);
        let trigger = trigger_press_pulse.clone();
        effect(move || {
            let tick = pulse_tick.get();
            if *last_tick.borrow() == tick {
                return;
            }
            *last_tick.borrow_mut() = tick;
            trigger();
        });
    }

    cleanup(move || {
        if let Some(prev) = flash_timer.borrow_mut().take() {
            prev.cancel();
        }
        press_motion.stop();
    });

    view().bind_motion(&press_motion).child(
        view()
            .size(px(tokens::CONTROL_LG + 6.0))
            .items_center()
            .justify_center()
            .rounded(px(ui::RADIUS_FULL))
            .bg(move || {
                if pressed_flash.get() {
                    ui::control_pressed_bg()
                } else {
                    AdaptiveColor::TRANSPARENT
                }
            })
            .border(px(tokens::BORDER))
            .border_color(move || {
                if pressed_flash.get() {
                    ui::control_hover_border()
                } else {
                    AdaptiveColor::TRANSPARENT
                }
            })
            .cursor_pointer()
            .transition()
            .style_with(move |s| ui::apply_spring_ease(s, ui::spring_snappy()))
            .focus_visible(|s| s.border_color(tokens::focus_border))
            .hover(|s| {
                s.scale(1.08)
                    .bg(ui::control_hover_bg())
                    .border_color(ui::control_hover_border())
            })
            .active(|s| s.scale(0.92).bg(ui::control_pressed_bg()))
            .disabled_style(|s| s.opacity(0.38))
            .disabled(disabled)
            .accessible(true)
            .role(AccessibilityRole::Button)
            .label(label)
            .on_press(move |ev: &PressEvent| {
                // Keyboard activation (Space / Enter on focused button) sets `clicks == 0`
                // and skips pointer `:active` styling; pulse it the same way as global Space.
                if ev.clicks == 0 {
                    trigger_press_pulse();
                }
                on_press();
            })
            .child(
                view()
                    .text_color(ui::control_fg())
                    .child(dynamic(move || media_svg(glyph(), 20.0))),
            ),
    )
}
