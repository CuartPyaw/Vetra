//! Dual-mode (Light / Dark) Apple Liquid Glass design tokens, optical specular
//! shadows, ambient backdrop, and capsule/floating-island controls built on
//! `nsh_core` and `nsh_base` with zero external theme polling.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use nsh_base::{
    Anchor, SelectEvent, SelectValue, Theme as BaseTheme, ToastManager, ToastMotion, ToastOptions,
    ToastStackState, ToastTransitionStatus, toast_stack,
};
use nsh_core::{
    TextShadow,
    color::Hsla,
    element::{FONT_MONO, FONT_SANS, IntoProp, LayoutTransition},
    geometry::Axis,
    platform::Appearance,
    prelude::*,
    time::now,
};
use nsh_omarchy::{self as om, IconName, tokens};

// ---- Dual-Mode Monochrome Apple Liquid Glass Theme ------------------------

/// Installs Vetra's dual-mode (Light / Dark) monochrome Apple Liquid Glass
/// palette and all semantic design tokens into NSH without watching any
/// external Omarchy theme configuration. Defaults to `Appearance::Dark` on
/// boot before the controller applies persisted theme settings.
pub fn init_liquid_glass_theme() {
    set_color_scheme(Appearance::Dark);

    let mut t = BaseTheme::default();
    let set_solid = |t: &mut BaseTheme, name: &str, light_hex: u32, dark_hex: u32| {
        let light: Hsla = rgb(light_hex).to_hsla();
        let dark: Hsla = rgb(dark_hex).to_hsla();
        t.set_color(name, AdaptiveColor::new(light, dark));
    };
    let set_alpha = |t: &mut BaseTheme, name: &str, light_rgba: u32, dark_rgba: u32| {
        let light: Hsla = rgba(light_rgba).to_hsla();
        let dark: Hsla = rgba(dark_rgba).to_hsla();
        t.set_color(name, AdaptiveColor::new(light, dark));
    };

    // Two monochrome stages only: cold white (#F8F9FB) / deep black (#050608)
    // and crisp frosted white / smoked-glass translucent surfaces.
    set_solid(&mut t, "background", 0xf8f9fb, 0x050608);
    set_alpha(&mut t, "surface", 0xffff_ffd4, 0x1012_18c4);
    set_alpha(&mut t, "card", 0xffff_ffd4, 0x1012_18c4);
    set_alpha(&mut t, "secondary", 0xffff_ffd8, 0x1012_18c4);
    set_alpha(&mut t, "popover", 0xffff_fff4, 0x0d0f_14f0);
    set_alpha(&mut t, "inset", 0xeef1_f6b8, 0x0506_0899);
    set_alpha(&mut t, "muted", 0xeef1_f6b8, 0x0506_0899);
    set_alpha(&mut t, "sidebar", 0xffff_ffdc, 0x0e10_15c8);

    // Crisp monochrome typography hierarchy (charcoal in light, off-white in dark).
    set_solid(&mut t, "foreground", 0x181c24, 0xdce4ee);
    set_solid(&mut t, "card-foreground", 0x181c24, 0xdce4ee);
    set_solid(&mut t, "popover-foreground", 0x181c24, 0xdce4ee);
    set_solid(&mut t, "secondary-foreground", 0x181c24, 0xdce4ee);
    set_solid(&mut t, "sidebar-foreground", 0x181c24, 0xdce4ee);
    set_solid(&mut t, "bright", 0x050608, 0xf8f9fb);
    set_solid(&mut t, "accent-foreground", 0x050608, 0xf8f9fb);
    set_solid(&mut t, "text-secondary", 0x5a6577, 0x8b95a5);
    set_solid(&mut t, "muted-foreground", 0x5a6577, 0x8b95a5);

    // Single accent spectrum: ice-blue (#7DD3FC) to cobalt-blue (#1D6FE8 / #2E9BFF).
    set_solid(&mut t, "omarchy-accent", 0x1d6fe8, 0x2e9bff);
    set_solid(&mut t, "primary", 0x1d6fe8, 0x2e9bff);
    set_solid(&mut t, "ring", 0x1d6fe8, 0x2e9bff);
    set_solid(&mut t, "on-accent", 0xffffff, 0xffffff);
    set_solid(&mut t, "primary-foreground", 0xffffff, 0xffffff);
    set_alpha(&mut t, "selection", 0x1d6f_e81c, 0xffff_ff1e);
    set_alpha(&mut t, "accent", 0x0506_0812, 0xffff_ff1e);
    set_alpha(&mut t, "border", 0x0506_0818, 0xffff_ff20);
    set_alpha(&mut t, "input", 0x0506_0822, 0xffff_ff24);

    // Restrained semantic status tones (avoiding neon/dopamine saturation).
    set_solid(&mut t, "danger", 0xc93b4b, 0xe05a68);
    set_solid(&mut t, "destructive", 0xc93b4b, 0xe05a68);
    set_solid(&mut t, "warning", 0xb47b24, 0xd4a054);
    set_solid(&mut t, "success", 0x228661, 0x52b890);

    // Disciplined monochrome + ice-to-cobalt series (zero purple/rainbow).
    set_solid(&mut t, "chart-1", 0x1d6fe8, 0x7dd3fc);
    set_solid(&mut t, "chart-2", 0x2e9bff, 0x2e9bff);
    set_solid(&mut t, "chart-3", 0x0f4fb8, 0x1d6fe8);
    set_solid(&mut t, "chart-4", 0x5a6577, 0x94a3b8);
    set_solid(&mut t, "chart-5", 0x334155, 0x475569);

    // Body: Inter / SF Pro; numeric readouts: SF Mono / JetBrains Mono.
    t.set_font(FONT_SANS, "Inter, SF Pro Text, sans-serif");
    t.set_font(FONT_MONO, "SF Mono, JetBrains Mono, monospace");

    t.set_number("radius", RADIUS_MD);
    set_tokens(t.into_tokens());
}

// ---- Geometry & Liquid Glass Optical Tokens -------------------------------

pub const RADIUS_SM: f32 = 8.0;
pub const RADIUS_MD: f32 = 10.0;
pub const RADIUS_LG: f32 = 14.0;
pub const RADIUS_XL: f32 = 18.0;
pub const RADIUS_GLASS: f32 = 20.0;
pub const RADIUS_FULL: f32 = 9999.0;

pub fn glass_canvas() -> AdaptiveColor {
    AdaptiveColor::rgb(0xf8f9fb, 0x050608)
}

pub fn glass_island_bg() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffff_ffdc), rgba(0x0e10_15c8))
}

pub fn glass_card_bg() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffff_ffd4), rgba(0x1012_18b4))
}

pub fn glass_dock_bg() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffff_ffe8), rgba(0x080a_0ee0))
}

pub fn player_scrim_strong() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xf8f9_fbd8), rgba(0x0506_08b8))
}

pub fn player_scrim_mid() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xf8f9_fb8c), rgba(0x0506_0870))
}

pub fn player_scrim_clear() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xf8f9_fb00), rgba(0x0506_0800))
}

pub fn glass_popover_bg() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffff_fff4), rgba(0x0d0f_14f0))
}

pub fn glass_inset_bg() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xeef1_f6b8), rgba(0x0506_0899))
}

pub fn glass_border() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x0506_0818), rgba(0xffff_ff22))
}

pub fn glass_border_strong() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x0506_082c), rgba(0xffff_ff36))
}

pub fn glass_hairline() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x0506_0812), rgba(0xffff_ff16))
}

pub fn glass_accent() -> AdaptiveColor {
    AdaptiveColor::rgb(0x1d6fe8, 0x2e9bff)
}

pub fn glass_accent_bright() -> AdaptiveColor {
    AdaptiveColor::rgb(0x2e9bff, 0x7dd3fc)
}

pub fn glass_accent_text() -> AdaptiveColor {
    AdaptiveColor::rgb(0x0f4fb8, 0xe8f7ff)
}

/// Top-left specular rim highlight for Liquid Glass linear sheen overlays.
pub fn glass_sheen_from() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffff_ff80), rgba(0xffff_ff16))
}

/// Mid-stop optical diffusion for Liquid Glass linear sheen overlays.
pub fn glass_sheen_via() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffff_ff24), rgba(0xffff_ff05))
}

/// Subtle cool ice-to-cobalt bottom-right tint for Liquid Glass sheen overlays.
pub fn glass_sheen_to() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x1d6f_e80c), rgba(0x0a84_ff0c))
}

/// Subtle frosted surface fill for icon wells, keycaps, and secondary pills.
pub fn glass_subtle_bg() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x0506_080a), rgba(0xffff_ff0e))
}

/// Ice-to-cobalt border highlight for hovered, focused, or selected glass surfaces.
pub fn glass_focus_border() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x1d6f_e878), rgba(0x7dd3_fc58))
}

/// Monochrome control button foreground: white in dark mode, black in light mode.
/// Control buttons keep transparent or translucent glass surfaces (never solid opaque discs).
pub fn control_fg() -> AdaptiveColor {
    AdaptiveColor::rgb(0x050608, 0xffffff)
}

pub fn control_hover_bg() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x0506_0814), rgba(0xffff_ff1a))
}

pub fn control_hover_border() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x0506_0824), rgba(0xffff_ff28))
}

pub fn control_pressed_bg() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x0506_0822), rgba(0xffff_ff29))
}

pub fn control_active_bg() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x0506_0818), rgba(0xffff_ff22))
}

pub fn control_active_border() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x0506_0848), rgba(0xffff_ff54))
}

/// Soft dark optical halo behind text layered over dynamic video/motion backdrops.
pub fn text_halo() -> [TextShadow; 1] {
    [TextShadow {
        color: rgba(0x0506_0899).into(),
        offset_x: px(0.0),
        offset_y: px(1.0),
        radius: px(6.0),
    }]
}

/// Subtle single-focus ice-to-cobalt optical sheen on both the cold white
/// `#F8F9FB` and deep black `#050608` stages (pure GSK radial gradients, zero
/// purple, zero offscreen blur).
pub fn ambient_backdrop() -> View {
    view()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .pointer_events(PointerEvents::None)
        .child(
            view()
                .absolute()
                .top(px(-240.0))
                .right(px(-140.0))
                .w(px(760.0))
                .h(px(560.0))
                .rounded(px(RADIUS_FULL))
                .bg_radial()
                .gradient_from(AdaptiveColor::new(rgba(0x2e9b_ff16), rgba(0x5ac8_fa14)))
                .gradient_via(AdaptiveColor::new(rgba(0x7dd3_fc0d), rgba(0x1d6f_e808)))
                .gradient_to(AdaptiveColor::new(rgba(0xf8f9_fb00), rgba(0x0506_0800))),
        )
}

/// Reusable Liquid Glass settings/content panel with diagonal frosted sheen
/// and crisp top specular rim highlight.
pub fn glass_panel(title: impl Into<SharedString>) -> View {
    view()
        .p(px(tokens::SPACE_4 + 2.0))
        .gap(px(tokens::SPACE_2))
        .rounded(px(RADIUS_XL))
        .bg(glass_card_bg())
        .bg_linear(deg(155.0))
        .gradient_from(glass_sheen_from())
        .gradient_via(glass_sheen_via())
        .gradient_to(glass_sheen_to())
        .border(px(tokens::BORDER))
        .border_color(glass_border())
        .shadow(glass_card_shadow())
        .dark(|s| s.shadow(dark_glass_card_shadow()))
        .child(
            text(title.into())
                .pb(px(tokens::SPACE_1))
                .text_size(px(tokens::TEXT_LG))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tokens::bright),
        )
}

/// Crisp Liquid Glass segmented tab pill with smooth ice-to-cobalt active
/// highlight, strong rim border, and spring press feel.
pub fn settings_tab_button(
    label: impl Into<SharedString>,
    test_id: &'static str,
    active: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label: SharedString = label.into();
    let active = computed(active);

    nsh_base::button()
        .test_id(test_id)
        .selected(move || active.get())
        .accessibility_label(Some(label.clone()))
        .on_press(on_press)
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .h(px(tokens::CONTROL_MD + 2.0))
        .px(px(tokens::SPACE_3 + 2.0))
        .rounded(px(RADIUS_FULL))
        .border(px(tokens::BORDER))
        .border_color(AdaptiveColor::TRANSPARENT)
        .bg(AdaptiveColor::TRANSPARENT)
        .text_size(px(tokens::TEXT_MD))
        .font_weight(FontWeight::MEDIUM)
        .text_color(tokens::secondary)
        .cursor_pointer()
        .transition()
        .style_with(move |s| apply_spring_ease(s, spring_snappy()))
        .hover(|s| {
            s.bg(control_hover_bg())
                .border_color(glass_border())
                .text_color(tokens::bright)
        })
        .active(|s| s.bg(control_pressed_bg()).scale(0.96))
        .focus_visible(|s| {
            s.outline(px(tokens::FOCUS_BORDER))
                .outline_color(glass_accent())
                .border_color(glass_focus_border())
        })
        .selected_style(|s| {
            s.bg(AdaptiveColor::new(rgba(0x1d6f_e81c), rgba(0x2e9b_ff24)))
                .border_color(glass_focus_border())
                .text_color(glass_accent_text())
                .shadow(glass_pill_shadow())
                .dark(|d| d.shadow(dark_glass_pill_shadow()))
        })
        .child(text(label).number_of_lines(1))
}

/// Clean horizontal settings row with title and optional caption on the left,
/// control slot on the right, and a subtle top hairline divider.
pub fn settings_row(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    trailing: impl IntoElement,
) -> View {
    let title: SharedString = title.into();
    let description: SharedString = description.into();

    let mut left = view()
        .flex_1()
        .min_w(px(0.0))
        .gap(px(2.0))
        .child(
            text(title)
                .text_size(px(tokens::TEXT_MD))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tokens::bright),
        );

    if !description.is_empty() {
        left = left.child(
            text(description)
                .text_size(px(tokens::TEXT_SM))
                .text_color(tokens::secondary),
        );
    }

    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(tokens::SPACE_4))
        .py(px(tokens::SPACE_2 + 2.0))
        .border_t(px(tokens::BORDER))
        .border_color(glass_hairline())
        .child(left)
        .child(view().flex_shrink_0().items_end().child(trailing))
}

// ---- Expressive Motion Tokens & Specs -------------------------------------

/// Default exponential damping rate (1/s) for 60fps pointer-following UI so
/// fast mouse flicks glide smoothly without jumping.
pub const MOUSE_DAMP_RATE: f32 = 18.0;

/// Frame-rate-independent exponential damping step: moves `current` toward
/// `target` without overshoot or discontinuous jumps.
pub fn exp_damp(current: f32, target: f32, rate: f32, dt_secs: f32) -> f32 {
    if !dt_secs.is_finite() || dt_secs <= 0.0 || !rate.is_finite() || rate <= 0.0 {
        return current;
    }
    let alpha = 1.0 - (-rate * dt_secs).exp();
    current + (target - current) * alpha
}

pub fn motion_duration(ms: f32) -> f32 {
    if reduce_motion() { 0.0 } else { ms }
}

/// Applies `spring` easing unless reduced motion is active, in which case
/// transitions snap immediately (`duration(0.0)`).
pub fn apply_spring_ease(
    s: nsh_core::element::StyleRefinement,
    spring: Spring,
) -> nsh_core::element::StyleRefinement {
    if reduce_motion() {
        s.duration(0.0)
    } else {
        s.ease_spring(spring)
    }
}

/// Bouncy spring with noticeable overshoot for popups, icons, and toggles.
pub fn spring_bouncy() -> Spring {
    Spring::new(260.0).damping_ratio(0.68)
}

/// Snappy spring for lively control entrances and value transitions.
pub fn spring_snappy() -> Spring {
    Spring::new(220.0).damping_ratio(0.76)
}

/// Nearly critically damped spring for smooth height reveal without clipping bounce.
pub fn spring_reveal() -> Spring {
    Spring::new(220.0).damping_ratio(0.88)
}

pub fn stagger_enter_spec() -> MotionSpec {
    MotionSpec::default()
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::TranslateY, [14.0, 0.0])
        .values(MotionChannel::Scale, [0.88, 1.0])
        .spring(spring_snappy())
}

pub fn stagger_exit_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(140.0).easing(Easing::EaseIn))
        .values(MotionChannel::Opacity, [1.0, 0.0])
        .values(MotionChannel::TranslateY, [0.0, 10.0])
        .values(MotionChannel::Scale, [1.0, 0.92])
}

pub fn value_label_enter_spec() -> MotionSpec {
    MotionSpec::default()
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::TranslateY, [10.0, 0.0])
        .spring(spring_snappy())
}

pub fn confirm_pulse_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(260.0).easing(Easing::EaseInOut)).track(
        MotionChannel::Scale,
        [
            Keyframe::at(0.0, 1.0),
            Keyframe::at(0.35, 1.055),
            Keyframe::at(0.7, 0.985),
            Keyframe::at(1.0, 1.0),
        ],
    )
}

pub fn toggle_bounce_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(280.0).easing(Easing::EaseOut)).track(
        MotionChannel::Scale,
        [
            Keyframe::at(0.0, 1.0),
            Keyframe::at(0.3, 0.88),
            Keyframe::at(0.65, 1.14),
            Keyframe::at(1.0, 1.0),
        ],
    )
}

/// Tactile press-down + spring rebound for keyboard-triggered Play/Pause (`Space` / `K`),
/// matching mouse `.active()` press scale (`0.92`) and snappy spring release.
pub fn play_toggle_press_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(240.0).easing(Easing::EaseOut)).track(
        MotionChannel::Scale,
        [
            Keyframe::at(0.0, 1.0),
            Keyframe::at(0.24, 0.90),
            Keyframe::at(0.62, 1.06),
            Keyframe::at(1.0, 1.0),
        ],
    )
}

/// Direction of a horizontal depth push/pop panel transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepthDirection {
    /// Moving forward (down the sidebar or entering Now Playing):
    /// incoming panel slides in from the right over the receding outgoing panel.
    Forward,
    /// Moving backward (up the sidebar or returning from Now Playing):
    /// outgoing panel glides off to the right revealing the emerging incoming panel.
    Backward,
}

/// Duration (ms) of the outgoing panel's fade/slide-out curve.
pub const DEPTH_EXIT_MS: u64 = 220;

/// Unmount delay (ms) after starting a depth cross-transition before dropping
/// the outgoing slot from the tree.
pub const DEPTH_UNMOUNT_MS: u64 = 240;

/// Crisp Apple-style spring (~260ms response, near-critically damped) for
/// horizontal depth push/pop page transitions.
pub fn spring_depth_push() -> Spring {
    Spring::new(260.0).damping_ratio(0.88)
}

/// Incoming panel motion for [`depth_page_stage`].
pub fn page_depth_enter_spec(direction: DepthDirection) -> MotionSpec {
    match direction {
        DepthDirection::Forward => MotionSpec::default()
            .values(MotionChannel::Opacity, [0.15, 1.0])
            .values(MotionChannel::TranslateX, [36.0, 0.0])
            .values(MotionChannel::Scale, [1.0, 1.0])
            .spring(spring_depth_push()),
        DepthDirection::Backward => MotionSpec::default()
            .values(MotionChannel::Opacity, [0.35, 1.0])
            .values(MotionChannel::TranslateX, [-18.0, 0.0])
            .values(MotionChannel::Scale, [0.965, 1.0])
            .spring(spring_depth_push()),
    }
}

/// Outgoing panel motion for [`depth_page_stage`].
pub fn page_depth_exit_spec(direction: DepthDirection) -> MotionSpec {
    match direction {
        DepthDirection::Forward => MotionSpec::new(
            KeyframeTiming::new(DEPTH_EXIT_MS as f32).easing(Easing::EaseOut),
        )
        .values(MotionChannel::Opacity, [1.0, 0.0])
        .values(MotionChannel::TranslateX, [0.0, -18.0])
        .values(MotionChannel::Scale, [1.0, 0.965]),
        DepthDirection::Backward => MotionSpec::new(
            KeyframeTiming::new((DEPTH_EXIT_MS - 10) as f32).easing(Easing::EaseOut),
        )
        .values(MotionChannel::Opacity, [1.0, 0.0])
        .values(MotionChannel::TranslateX, [0.0, 36.0])
        .values(MotionChannel::Scale, [1.0, 1.0]),
    }
}

/// Maximum number of leading media cards that cascade with a stagger delay so
/// large libraries never leave offscreen items waiting to settle.
pub const MAX_STAGGER_CARDS: usize = 8;

/// Per-card cascade interval (ms) for library card in-place bounce waves.
pub const CARD_STAGGER_STEP_MS: f32 = 35.0;

/// Lively Apple-style spring (~260ms response, damping ratio 0.72) with a subtle
/// upward overshoot for in-place video card bounce transitions.
pub fn spring_card_bounce() -> Spring {
    Spring::new(260.0).damping_ratio(0.72)
}

/// Computes the stagger delay (ms) for card `index` out of `total`, cascading
/// left-to-right on [`DepthDirection::Forward`] and right-to-left on
/// [`DepthDirection::Backward`] across the leading [`MAX_STAGGER_CARDS`] items.
pub fn card_stagger_delay_ms(index: usize, total: usize, direction: DepthDirection) -> f32 {
    let capped_total = total.min(MAX_STAGGER_CARDS);
    if capped_total <= 1 || index >= capped_total {
        return 0.0;
    }
    let order = match direction {
        DepthDirection::Forward => index,
        DepthDirection::Backward => capped_total - 1 - index,
    };
    order as f32 * CARD_STAGGER_STEP_MS
}

/// Triggers an in-place vertical bounce (`+10px -> 0` Y, `0.94 -> 1.0` scale,
/// `0.65 -> 1.0` opacity, zero horizontal translation) on `card_motion` with a
/// per-card stagger wave. Keeps the existing card and cover image mounted in
/// place so tab switches feel lively with zero horizontal drift or ghosting.
pub fn play_card_stagger(
    card_motion: Motion,
    index: usize,
    total: usize,
    direction: DepthDirection,
) {
    card_motion.stop();
    if reduce_motion() {
        card_motion.reset();
        return;
    }
    let delay_ms = card_stagger_delay_ms(index, total, direction);
    card_motion.value(MotionChannel::Opacity).set(0.65);
    card_motion.value(MotionChannel::TranslateY).set(10.0);
    card_motion.value(MotionChannel::Scale).set(0.94);
    let mut spec = MotionSpec::default()
        .values(MotionChannel::Opacity, [0.65, 1.0])
        .values(MotionChannel::TranslateY, [10.0, 0.0])
        .values(MotionChannel::Scale, [0.94, 1.0])
        .spring(spring_card_bounce());
    if delay_ms > 0.0 {
        spec = spec.timing(|t| t.delay(delay_ms));
    }
    let _ = card_motion.play(spec);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StageTransition {
    DepthPush,
    Crossfade,
}

fn page_crossfade_enter_spec() -> MotionSpec {
    MotionSpec::default()
        .values(MotionChannel::Opacity, [0.25, 1.0])
        .spring(spring_reveal())
}

fn page_crossfade_exit_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(180.0).easing(Easing::EaseOut))
        .values(MotionChannel::Opacity, [1.0, 0.0])
}

/// Two-slot ping-pong stage that performs macOS/iOS-style horizontal depth
/// push/pop cross-transitions whenever `key()` changes.
///
/// The outgoing slot keeps its already-mounted live subtree (preserving scroll
/// offset, thumbnails, and video frame) while animating out as non-interactive,
/// eliminating any black flash between pages and cleanly supporting rapid
/// interruptions.
pub fn depth_page_stage<K, E>(
    key: impl Fn() -> K + 'static,
    direction: impl Fn(&K, &K) -> DepthDirection + 'static,
    render: impl Fn(K) -> E + Clone + 'static,
) -> View
where
    K: Clone + PartialEq + 'static,
    E: IntoElement + 'static,
{
    page_stage_inner(key, direction, StageTransition::DepthPush, render)
}

/// Two-slot ping-pong stage that crossfades in place (zero horizontal or
/// vertical translation) whenever `key()` changes, pairing cleanly with
/// in-place card bounce animations inside the incoming content.
pub fn crossfade_page_stage<K, E>(
    key: impl Fn() -> K + 'static,
    render: impl Fn(K) -> E + Clone + 'static,
) -> View
where
    K: Clone + PartialEq + 'static,
    E: IntoElement + 'static,
{
    page_stage_inner(
        key,
        |_, _| DepthDirection::Forward,
        StageTransition::Crossfade,
        render,
    )
}

fn page_stage_inner<K, E>(
    key: impl Fn() -> K + 'static,
    direction: impl Fn(&K, &K) -> DepthDirection + 'static,
    transition: StageTransition,
    render: impl Fn(K) -> E + Clone + 'static,
) -> View
where
    K: Clone + PartialEq + 'static,
    E: IntoElement + 'static,
{
    let initial = untracked(&key);
    let slot_keys = [
        signal(Some((0u64, initial.clone()))),
        signal(None::<(u64, K)>),
    ];
    let slot_active = [signal(true), signal(false)];
    let slot_z = [signal(1i32), signal(0i32)];
    let slot_motions = [motion(), motion()];
    let active_slot = stored(0usize);
    let prev_key = stored(initial);
    let generation = stored(0u64);

    effect(move || {
        let next = key();
        untracked(|| {
            let prev = prev_key.with(|p| p.clone());
            if prev == next {
                return;
            }
            prev_key.replace(next.clone());
            let current_gen = generation.get().wrapping_add(1);
            generation.replace(current_gen);

            let old_idx = active_slot.get();
            let new_idx = 1 - old_idx;

            if reduce_motion() {
                slot_motions[0].reset();
                slot_motions[1].reset();
                slot_active[old_idx].set(false);
                slot_keys[old_idx].set(None);
                slot_z[old_idx].set(0);
                slot_z[new_idx].set(1);
                slot_active[new_idx].set(true);
                slot_keys[new_idx].set(Some((current_gen, next)));
                active_slot.replace(new_idx);
                return;
            }

            let out_m = slot_motions[old_idx];
            let in_m = slot_motions[new_idx];
            out_m.stop();
            in_m.stop();

            // Animate the existing live slot out without rebuilding it.
            slot_active[old_idx].set(false);

            let unmount_ms = match transition {
                StageTransition::DepthPush => {
                    let dir = direction(&prev, &next);
                    match dir {
                        DepthDirection::Forward => {
                            slot_z[old_idx].set(0);
                            slot_z[new_idx].set(1);
                        }
                        DepthDirection::Backward => {
                            slot_z[new_idx].set(0);
                            slot_z[old_idx].set(1);
                        }
                    }
                    let _ = out_m.play(page_depth_exit_spec(dir));
                    match dir {
                        DepthDirection::Forward => {
                            in_m.value(MotionChannel::Opacity).set(0.15);
                            in_m.value(MotionChannel::TranslateX).set(36.0);
                            in_m.value(MotionChannel::Scale).set(1.0);
                        }
                        DepthDirection::Backward => {
                            in_m.value(MotionChannel::Opacity).set(0.35);
                            in_m.value(MotionChannel::TranslateX).set(-18.0);
                            in_m.value(MotionChannel::Scale).set(0.965);
                        }
                    }
                    slot_active[new_idx].set(true);
                    slot_keys[new_idx].set(Some((current_gen, next)));
                    let _ = in_m.play(page_depth_enter_spec(dir));
                    DEPTH_UNMOUNT_MS
                }
                StageTransition::Crossfade => {
                    slot_z[old_idx].set(0);
                    slot_z[new_idx].set(1);
                    let _ = out_m.play(page_crossfade_exit_spec());
                    in_m.value(MotionChannel::Opacity).set(0.25);
                    slot_active[new_idx].set(true);
                    slot_keys[new_idx].set(Some((current_gen, next)));
                    let _ = in_m.play(page_crossfade_enter_spec());
                    200
                }
            };

            active_slot.replace(new_idx);

            drop(set_timeout(Duration::from_millis(unmount_ms), move || {
                if generation.get() == current_gen {
                    slot_keys[old_idx].set(None);
                    slot_motions[old_idx].reset();
                }
            }));
        });
    });

    cleanup(move || {
        slot_motions[0].stop();
        slot_motions[1].stop();
    });

    let build_slot = |idx: usize| {
        let key_sig = slot_keys[idx];
        let active_sig = slot_active[idx];
        let z_sig = slot_z[idx];
        let slot_motion = slot_motions[idx];
        let render = render.clone();
        view()
            .absolute()
            .inset_0()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .z_index(move || z_sig.get())
            .pointer_events(move || {
                if active_sig.get() {
                    PointerEvents::Auto
                } else {
                    PointerEvents::None
                }
            })
            .accessibility_elements_hidden(move || !active_sig.get())
            .bind_motion(&slot_motion)
            .child(dynamic(move || key_sig.get().map(|(_, k)| render(k))))
    };

    view()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .relative()
        .overflow_hidden()
        .child(build_slot(0))
        .child(build_slot(1))
}

/// Depth push/pop stage that keeps one primary domain (`keep_key`) mounted in
/// a persistent slot (switched to `Display::None` after its exit transition)
/// while sibling domains cross-transition in a two-slot ping-pong stage.
pub fn depth_page_stage_keep_alive<K, E>(
    key: impl Fn() -> K + 'static,
    keep_key: K,
    direction: impl Fn(&K, &K) -> DepthDirection + 'static,
    render_keep: impl Fn() -> E + 'static,
    render_other: impl Fn(K) -> E + Clone + 'static,
) -> View
where
    K: Clone + PartialEq + 'static,
    E: IntoElement + 'static,
{
    let initial = untracked(&key);
    let init_is_keep = initial == keep_key;

    let keep_visible = signal(init_is_keep);
    let keep_active = signal(init_is_keep);
    let keep_z = signal(if init_is_keep { 1i32 } else { 0i32 });
    let keep_motion = motion();

    let other_keys = [
        signal(if init_is_keep {
            None
        } else {
            Some((0u64, initial.clone()))
        }),
        signal(None::<(u64, K)>),
    ];
    let other_active = [signal(!init_is_keep), signal(false)];
    let other_z = [signal(if init_is_keep { 0i32 } else { 1i32 }), signal(0i32)];
    let other_motions = [motion(), motion()];
    let active_other = stored(0usize);

    let prev_key = stored(initial);
    let generation = stored(0u64);
    let keep_cmp = keep_key.clone();

    let prime_enter = |m: Motion, dir: DepthDirection| match dir {
        DepthDirection::Forward => {
            m.value(MotionChannel::Opacity).set(0.15);
            m.value(MotionChannel::TranslateX).set(36.0);
            m.value(MotionChannel::Scale).set(1.0);
        }
        DepthDirection::Backward => {
            m.value(MotionChannel::Opacity).set(0.35);
            m.value(MotionChannel::TranslateX).set(-18.0);
            m.value(MotionChannel::Scale).set(0.965);
        }
    };

    effect(move || {
        let next = key();
        untracked(|| {
            let prev = prev_key.with(|p| p.clone());
            if prev == next {
                return;
            }
            prev_key.replace(next.clone());
            let current_gen = generation.get().wrapping_add(1);
            generation.replace(current_gen);

            let prev_is_keep = prev == keep_cmp;
            let next_is_keep = next == keep_cmp;
            let old_o = active_other.get();
            let new_o = 1 - old_o;

            if reduce_motion() {
                keep_motion.reset();
                other_motions[0].reset();
                other_motions[1].reset();
                other_active[0].set(false);
                other_active[1].set(false);
                other_keys[0].set(None);
                other_keys[1].set(None);
                other_z[0].set(0);
                other_z[1].set(0);
                if next_is_keep {
                    keep_z.set(1);
                    keep_active.set(true);
                    keep_visible.set(true);
                } else {
                    keep_active.set(false);
                    keep_visible.set(false);
                    keep_z.set(0);
                    other_z[new_o].set(1);
                    other_active[new_o].set(true);
                    other_keys[new_o].set(Some((current_gen, next)));
                    active_other.replace(new_o);
                }
                return;
            }

            let dir = direction(&prev, &next);
            keep_motion.stop();
            other_motions[0].stop();
            other_motions[1].stop();

            if next_is_keep {
                other_active[old_o].set(false);
                other_active[new_o].set(false);
                other_keys[new_o].set(None);
                other_z[new_o].set(0);
                match dir {
                    DepthDirection::Forward => {
                        other_z[old_o].set(0);
                        keep_z.set(1);
                    }
                    DepthDirection::Backward => {
                        keep_z.set(0);
                        other_z[old_o].set(1);
                    }
                }
                let _ = other_motions[old_o].play(page_depth_exit_spec(dir));
                prime_enter(keep_motion, dir);
                keep_visible.set(true);
                keep_active.set(true);
                let _ = keep_motion.play(page_depth_enter_spec(dir));
                drop(set_timeout(Duration::from_millis(DEPTH_UNMOUNT_MS), move || {
                    if generation.get() == current_gen {
                        other_keys[old_o].set(None);
                        other_motions[old_o].reset();
                    }
                }));
            } else if prev_is_keep {
                keep_active.set(false);
                other_active[old_o].set(false);
                other_keys[old_o].set(None);
                other_z[old_o].set(0);
                match dir {
                    DepthDirection::Forward => {
                        keep_z.set(0);
                        other_z[new_o].set(1);
                    }
                    DepthDirection::Backward => {
                        other_z[new_o].set(0);
                        keep_z.set(1);
                    }
                }
                let _ = keep_motion.play(page_depth_exit_spec(dir));
                prime_enter(other_motions[new_o], dir);
                other_active[new_o].set(true);
                other_keys[new_o].set(Some((current_gen, next)));
                active_other.replace(new_o);
                let _ = other_motions[new_o].play(page_depth_enter_spec(dir));
                drop(set_timeout(Duration::from_millis(DEPTH_UNMOUNT_MS), move || {
                    if generation.get() == current_gen {
                        keep_visible.set(false);
                        keep_motion.reset();
                    }
                }));
            } else {
                keep_visible.set(false);
                keep_active.set(false);
                keep_z.set(0);
                other_active[old_o].set(false);
                match dir {
                    DepthDirection::Forward => {
                        other_z[old_o].set(0);
                        other_z[new_o].set(1);
                    }
                    DepthDirection::Backward => {
                        other_z[new_o].set(0);
                        other_z[old_o].set(1);
                    }
                }
                let _ = other_motions[old_o].play(page_depth_exit_spec(dir));
                prime_enter(other_motions[new_o], dir);
                other_active[new_o].set(true);
                other_keys[new_o].set(Some((current_gen, next)));
                active_other.replace(new_o);
                let _ = other_motions[new_o].play(page_depth_enter_spec(dir));
                drop(set_timeout(Duration::from_millis(DEPTH_UNMOUNT_MS), move || {
                    if generation.get() == current_gen {
                        other_keys[old_o].set(None);
                        other_motions[old_o].reset();
                    }
                }));
            }
        });
    });

    cleanup(move || {
        keep_motion.stop();
        other_motions[0].stop();
        other_motions[1].stop();
    });

    let keep_slot = view()
        .absolute()
        .inset_0()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .z_index(move || keep_z.get())
        .style_with(move |s| if keep_visible.get() { s } else { s.hidden() })
        .pointer_events(move || {
            if keep_active.get() {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .accessibility_elements_hidden(move || !keep_active.get())
        .bind_motion(&keep_motion)
        .child(render_keep());

    let build_other = |idx: usize| {
        let key_sig = other_keys[idx];
        let active_sig = other_active[idx];
        let z_sig = other_z[idx];
        let slot_motion = other_motions[idx];
        let render = render_other.clone();
        view()
            .absolute()
            .inset_0()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .z_index(move || z_sig.get())
            .pointer_events(move || {
                if active_sig.get() {
                    PointerEvents::Auto
                } else {
                    PointerEvents::None
                }
            })
            .accessibility_elements_hidden(move || !active_sig.get())
            .bind_motion(&slot_motion)
            .child(dynamic(move || key_sig.get().map(|(_, k)| render(k))))
    };

    view()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .relative()
        .overflow_hidden()
        .child(keep_slot)
        .child(build_other(0))
        .child(build_other(1))
}

fn vertical_reveal_enter_spec() -> MotionSpec {
    MotionSpec::default()
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::TranslateY, [14.0, 0.0])
        .spring(spring_reveal())
}

fn vertical_reveal_exit_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(160.0).easing(Easing::EaseIn))
        .values(MotionChannel::Opacity, [1.0, 0.0])
        .values(MotionChannel::TranslateY, [0.0, 10.0])
}

/// Smoothly expands/collapses a docked bottom bar (such as the floating
/// mini-player) with clipped spring height and subtle vertical fade/slide.
pub fn vertical_reveal_slide<E: IntoElement + 'static>(
    open: Memo<bool>,
    content: impl Fn() -> E + 'static,
) -> impl IntoElement {
    let slide_motion = motion();
    let initial = untracked(|| open.get());
    let was_open = stored(initial);

    effect(move || {
        let is_open = open.get();
        untracked(|| {
            if was_open.replace(is_open) == is_open {
                return;
            }
            slide_motion.stop();
            if reduce_motion() {
                slide_motion.reset();
                return;
            }
            if is_open {
                slide_motion.value(MotionChannel::Opacity).set(0.0);
                slide_motion.value(MotionChannel::TranslateY).set(14.0);
                let _ = slide_motion.play(vertical_reveal_enter_spec());
            } else {
                let _ = slide_motion.play(vertical_reveal_exit_spec());
            }
        });
    });

    cleanup(move || {
        slide_motion.stop();
    });

    nsh_base::collapsible()
        .open(move || open.get())
        .reveal(true)
        .reveal_spring(Some(spring_reveal()))
        .content(view().bind_motion(&slide_motion).child(content()))
}

/// Scroll offset (in points) past which the floating "回到顶部" button appears.
pub const BACK_TO_TOP_THRESHOLD: f32 = 240.0;

/// Scroll offset (in points) past which a fixed page header shows its bottom divider.
pub const HEADER_DIVIDER_THRESHOLD: f32 = 4.0;

fn action_press_pulse_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(220.0).easing(Easing::EaseOut)).track(
        MotionChannel::Scale,
        [
            Keyframe::at(0.0, 0.96),
            Keyframe::at(0.45, 1.035),
            Keyframe::at(0.78, 0.992),
            Keyframe::at(1.0, 1.0),
        ],
    )
}

fn action_icon_pop_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(240.0).easing(Easing::EaseOut))
        .track(
            MotionChannel::Scale,
            [
                Keyframe::at(0.0, 0.92),
                Keyframe::at(0.45, 1.18),
                Keyframe::at(0.78, 0.97),
                Keyframe::at(1.0, 1.0),
            ],
        )
        .track(
            MotionChannel::TranslateY,
            [
                Keyframe::at(0.0, 1.0),
                Keyframe::at(0.45, -1.5),
                Keyframe::at(1.0, 0.0),
            ],
        )
}

fn clear_btn_enter_spec() -> MotionSpec {
    MotionSpec::default()
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::Scale, [0.65, 1.0])
        .spring(spring_snappy())
}

fn clear_btn_exit_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(120.0).easing(Easing::EaseIn))
        .values(MotionChannel::Opacity, [1.0, 0.0])
        .values(MotionChannel::Scale, [1.0, 0.65])
}

fn back_to_top_enter_spec() -> MotionSpec {
    MotionSpec::default()
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::TranslateY, [10.0, 0.0])
        .values(MotionChannel::Scale, [0.88, 1.0])
        .spring(spring_snappy())
}

fn back_to_top_exit_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(140.0).easing(Easing::EaseIn))
        .values(MotionChannel::Opacity, [1.0, 0.0])
        .values(MotionChannel::TranslateY, [0.0, 8.0])
        .values(MotionChannel::Scale, [1.0, 0.9])
}

/// Vertical scroll container with native desktop smooth mouse-wheel gliding
/// (`smoothWheel`). Keeps platform-adaptive wheel step height and default
/// edge bounce, and automatically respects system `reduce_motion`.
pub fn smooth_scroll() -> Scroll {
    scroll().smooth_wheel(true)
}

/// Programmatically scrolls `scroll_ref` back to the top, animated unless
/// reduced motion is active.
pub fn scroll_to_top(scroll_ref: ElementRef) {
    scroll_ref.scroll_to(Point::default(), !reduce_motion());
}

/// Smooth-scrolls `scroll_ref` to the top whenever `tick` increments after
/// initial mount (e.g. re-clicking the active sidebar item).
pub fn bind_scroll_to_top(scroll_ref: ElementRef, tick: Signal<u64>) {
    let seen = stored(untracked(|| tick.get()));
    effect(move || {
        let current = tick.get();
        if seen.replace(current) != current {
            scroll_to_top(scroll_ref);
        }
    });
}

/// Smooth-scrolling container with a floating circular "回到顶部" button that
/// lifts into view once scrolled past [`BACK_TO_TOP_THRESHOLD`] points.
pub fn smooth_scroll_with_back_to_top(
    scroll_ref: ElementRef,
    test_id: Option<&'static str>,
    content: impl IntoElement,
) -> View {
    smooth_scroll_with_back_to_top_inner(scroll_ref, test_id, None, content)
}

/// Same as [`smooth_scroll_with_back_to_top`], while also updating `scrolled`
/// once the vertical scroll offset passes [`HEADER_DIVIDER_THRESHOLD`].
pub fn smooth_scroll_with_back_to_top_tracking(
    scroll_ref: ElementRef,
    test_id: Option<&'static str>,
    scrolled: Signal<bool>,
    content: impl IntoElement,
) -> View {
    smooth_scroll_with_back_to_top_inner(scroll_ref, test_id, Some(scrolled), content)
}

/// Updates back-to-top and header-divider signals from a vertical scroll offset.
pub fn track_scroll_offset(
    offset_y: f32,
    show_top: Signal<bool>,
    scrolled: Option<Signal<bool>>,
) {
    let next_top = offset_y > BACK_TO_TOP_THRESHOLD;
    if show_top.get_untracked() != next_top {
        show_top.set(next_top);
    }
    if let Some(scrolled_sig) = scrolled {
        let next_scrolled = offset_y > HEADER_DIVIDER_THRESHOLD;
        if scrolled_sig.get_untracked() != next_scrolled {
            scrolled_sig.set(next_scrolled);
        }
    }
}

/// Wraps any scrollable view (`smooth_scroll` or `virtual_list`) with the
/// floating circular "回到顶部" button driven by `show_top` and `scroll_ref`.
pub fn scroll_overlay_with_back_to_top(
    scroll_ref: ElementRef,
    show_top: Signal<bool>,
    scroller: impl IntoElement,
) -> View {
    let mounted = signal(false);
    let shown = stored(false);
    let generation = stored(0u64);
    let btn_motion = motion();

    effect(move || {
        let visible = show_top.get();
        untracked(|| {
            if shown.replace(visible) == visible {
                return;
            }
            let current = generation.get().wrapping_add(1);
            generation.replace(current);
            if visible {
                mounted.set(true);
                btn_motion.play(back_to_top_enter_spec());
            } else if reduce_motion() {
                btn_motion.stop();
                mounted.set(false);
            } else {
                btn_motion.play(back_to_top_exit_spec());
                drop(set_timeout(Duration::from_millis(150), move || {
                    if generation.get() == current {
                        mounted.set(false);
                    }
                }));
            }
        });
    });

    cleanup(move || {
        btn_motion.stop();
    });

    view()
        .flex_1()
        .min_h(px(0.0))
        .relative()
        .child(scroller)
        .child(
            view()
                .absolute()
                .right(px(tokens::SPACE_4))
                .bottom(px(tokens::SPACE_4))
                .pointer_events(move || {
                    if show_top.get() {
                        PointerEvents::Auto
                    } else {
                        PointerEvents::None
                    }
                })
                .bind_motion(&btn_motion)
                .child(when(mounted, move || {
                    view()
                        .size(px(40.0))
                        .rounded(px(RADIUS_FULL))
                        .bg(glass_popover_bg())
                        .bg_linear(deg(155.0))
                        .gradient_from(glass_sheen_from())
                        .gradient_to(glass_sheen_to())
                        .border(px(tokens::BORDER))
                        .border_color(glass_border_strong())
                        .shadow(popover_shadow())
                        .dark(|s| s.shadow(dark_popover_shadow()))
                        .items_center()
                        .justify_center()
                        .text_color(control_fg())
                        .cursor_pointer()
                        .transition_all()
                        .style_with(|s| apply_spring_ease(s, spring_snappy()))
                        .hover(|s| {
                            s.bg(control_hover_bg())
                                .border_color(control_active_border())
                                .text_color(control_fg())
                                .scale(1.06)
                        })
                        .active(|s| s.bg(control_pressed_bg()).scale(0.92))
                        .accessible(true)
                        .role(AccessibilityRole::Button)
                        .label("回到顶部")
                        .test_id("back-to-top")
                        .on_press(move |_: &PressEvent| scroll_to_top(scroll_ref))
                        .child(om::icon(IconName::ArrowUp))
                })),
        )
}

fn smooth_scroll_with_back_to_top_inner(
    scroll_ref: ElementRef,
    test_id: Option<&'static str>,
    scrolled: Option<Signal<bool>>,
    content: impl IntoElement,
) -> View {
    let show_top = signal(false);

    let mut scroller = smooth_scroll()
        .flex_1()
        .min_h(px(0.0))
        .element_ref(&scroll_ref)
        .event_throttle(32.0)
        .on_scroll(move |e: &ScrollEvent| {
            track_scroll_offset(e.offset.y.0, show_top, scrolled);
        })
        .child(content);

    if let Some(id) = test_id {
        scroller = scroller.test_id(id);
    }

    scroll_overlay_with_back_to_top(scroll_ref, show_top, scroller)
}

/// Drives staggered enter/exit animations across `motions` whenever `open`
/// toggles, matching reveal containers that mount content only once opened.
pub fn bind_stagger_reveal<const N: usize>(
    open: impl Fn() -> bool + 'static,
    motions: [Motion; N],
) {
    let running: Rc<RefCell<Option<Animation>>> = Rc::new(RefCell::new(None));
    let running_cleanup = Rc::clone(&running);
    // Reveal containers mount content only after `open` turns true, so start
    // `was_open` at `false` to ensure the very first open plays the stagger.
    let was_open = stored(false);

    if untracked(&open) && !reduce_motion() {
        for m in motions {
            m.value(MotionChannel::Opacity).set(0.0);
            m.value(MotionChannel::TranslateY).set(14.0);
            m.value(MotionChannel::Scale).set(0.88);
        }
    }

    effect(move || {
        let is_open = open();
        untracked(|| {
            if was_open.replace(is_open) == is_open {
                return;
            }
            if let Some(anim) = running.borrow_mut().take() {
                anim.stop();
            }
            let reduced = reduce_motion();
            if is_open {
                if !reduced {
                    for m in motions {
                        m.value(MotionChannel::Opacity).set(0.0);
                        m.value(MotionChannel::TranslateY).set(14.0);
                        m.value(MotionChannel::Scale).set(0.88);
                    }
                }
                let interval = if reduced { 0.0 } else { 35.0 };
                let anim = Animation::stagger(
                    interval,
                    motions.map(|m| m.animation(stagger_enter_spec())),
                );
                let _ = anim.start();
                *running.borrow_mut() = Some(anim);
            } else {
                let interval = if reduced { 0.0 } else { 20.0 };
                let anim = Animation::stagger_from(
                    interval,
                    StaggerFrom::Last,
                    motions.map(|m| m.animation(stagger_exit_spec())),
                );
                let _ = anim.start();
                *running.borrow_mut() = Some(anim);
            }
        });
    });

    cleanup(move || {
        if let Some(anim) = running_cleanup.borrow_mut().take() {
            anim.stop();
        }
    });
}

/// Horizontally reveals/collapses `content` with the same `spring_reveal`
/// clipped layout animation that `nsh_base::collapsible` uses vertically.
pub fn horizontal_reveal<E: IntoElement + 'static>(
    open: Memo<bool>,
    content: impl Fn() -> E + 'static,
) -> impl IntoElement {
    let region = element_ref();
    let initial = untracked(|| open.get());
    let mounted = signal(initial);
    let shown = stored(initial);
    let generation = stored(0u64);

    effect(move || {
        let is_open = open.get();
        untracked(|| {
            if shown.replace(is_open) == is_open {
                return;
            }
            let current = generation.get().wrapping_add(1);
            generation.replace(current);
            let animated = !reduce_motion();
            let transition = LayoutTransition::spring(spring_reveal());
            if animated {
                region.animate_layout(transition);
            }
            if is_open || !animated {
                mounted.set(is_open);
                return;
            }
            drop(set_timeout(
                Duration::from_millis(transition.run_ms() as u64),
                move || {
                    if generation.get() == current {
                        mounted.set(false);
                    }
                },
            ));
        });
    });

    view()
        .element_ref(&region)
        .flex_shrink_0()
        .min_h(px(0.0))
        .overflow_hidden()
        .accessibility_elements_hidden(move || !open.get())
        .style_with(move |s| {
            if open.get() {
                s
            } else {
                s.w(px(0.0)).pointer_events(PointerEvents::None)
            }
        })
        .child(when(mounted, content))
}

/// Strict two-layer Vetra optical shadow:
/// 1) neutral dark ambient shadow
/// 2) very faint cool ice-to-cobalt transmitted shadow (no neon outer glow).
///
/// Tuned for airy clarity on the Light `#F8F9FB` stage while remaining grounded
/// in Dark mode; components in this module layer `.dark(|s| s.shadow(...))` for
/// deeper dark-stage ambient elevation.
pub fn glass_island_shadow() -> [BoxShadow; 2] {
    [
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(14.0),
            blur: px(34.0),
            spread: px(-6.0),
            color: rgba(0x0000_0028).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(4.0),
            blur: px(18.0),
            spread: px(-4.0),
            color: rgba(0x1d6f_e814).into(),
            inset: false,
        },
    ]
}

fn dark_glass_island_shadow() -> [BoxShadow; 2] {
    [
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(14.0),
            blur: px(34.0),
            spread: px(-6.0),
            color: rgba(0x0000_0078).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(4.0),
            blur: px(18.0),
            spread: px(-4.0),
            color: rgba(0x38bd_f812).into(),
            inset: false,
        },
    ]
}

pub fn glass_card_shadow() -> [BoxShadow; 2] {
    [
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(6.0),
            blur: px(18.0),
            spread: px(-4.0),
            color: rgba(0x0000_001c).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(2.0),
            blur: px(12.0),
            spread: px(-3.0),
            color: rgba(0x1d6f_e80e).into(),
            inset: false,
        },
    ]
}

fn dark_glass_card_shadow() -> [BoxShadow; 2] {
    [
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(6.0),
            blur: px(18.0),
            spread: px(-4.0),
            color: rgba(0x0000_0052).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(2.0),
            blur: px(12.0),
            spread: px(-3.0),
            color: rgba(0x38bd_f80c).into(),
            inset: false,
        },
    ]
}

pub fn card_hover_shadow() -> [BoxShadow; 2] {
    [
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(12.0),
            blur: px(28.0),
            spread: px(-4.0),
            color: rgba(0x0000_002a).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(4.0),
            blur: px(16.0),
            spread: px(-3.0),
            color: rgba(0x2e9b_ff18).into(),
            inset: false,
        },
    ]
}

pub fn glass_pill_shadow() -> [BoxShadow; 2] {
    [
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(2.0),
            blur: px(8.0),
            spread: px(-2.0),
            color: rgba(0x0000_0016).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(1.0),
            blur: px(6.0),
            spread: px(-1.0),
            color: rgba(0x2e9b_ff0d).into(),
            inset: false,
        },
    ]
}

fn dark_glass_pill_shadow() -> [BoxShadow; 2] {
    [
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(2.0),
            blur: px(8.0),
            spread: px(-2.0),
            color: rgba(0x0000_0042).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(1.0),
            blur: px(6.0),
            spread: px(-1.0),
            color: rgba(0x5ac8_fa0d).into(),
            inset: false,
        },
    ]
}

pub fn glass_primary_pill_shadow() -> [BoxShadow; 2] {
    [
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(4.0),
            blur: px(14.0),
            spread: px(-3.0),
            color: rgba(0x0000_0022).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(2.0),
            blur: px(12.0),
            spread: px(-2.0),
            color: rgba(0x1d6f_e81c).into(),
            inset: false,
        },
    ]
}

fn dark_glass_primary_pill_shadow() -> [BoxShadow; 2] {
    [
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(4.0),
            blur: px(14.0),
            spread: px(-3.0),
            color: rgba(0x0000_0054).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(2.0),
            blur: px(12.0),
            spread: px(-2.0),
            color: rgba(0x2e9b_ff1c).into(),
            inset: false,
        },
    ]
}

pub fn glass_dock_shadow() -> [BoxShadow; 2] {
    [
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(-4.0),
            blur: px(16.0),
            spread: px(-4.0),
            color: rgba(0x0000_001c).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(-1.0),
            blur: px(10.0),
            spread: px(-2.0),
            color: rgba(0x1d6f_e80c).into(),
            inset: false,
        },
    ]
}

pub fn floating_shadow() -> [BoxShadow; 2] {
    [
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(12.0),
            blur: px(30.0),
            spread: px(-5.0),
            color: rgba(0x0000_0028).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(3.0),
            blur: px(14.0),
            spread: px(-3.0),
            color: rgba(0x1d6f_e812).into(),
            inset: false,
        },
    ]
}

fn dark_floating_shadow() -> [BoxShadow; 2] {
    [
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(12.0),
            blur: px(30.0),
            spread: px(-5.0),
            color: rgba(0x0000_006c).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(3.0),
            blur: px(14.0),
            spread: px(-3.0),
            color: rgba(0x38bd_f812).into(),
            inset: false,
        },
    ]
}

pub fn popover_shadow() -> [BoxShadow; 2] {
    [
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(16.0),
            blur: px(36.0),
            spread: px(-6.0),
            color: rgba(0x0000_0030).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(4.0),
            blur: px(18.0),
            spread: px(-4.0),
            color: rgba(0x1d6f_e814).into(),
            inset: false,
        },
    ]
}

fn dark_popover_shadow() -> [BoxShadow; 2] {
    [
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(16.0),
            blur: px(36.0),
            spread: px(-6.0),
            color: rgba(0x0000_0082).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.0),
            offset_y: px(4.0),
            blur: px(18.0),
            spread: px(-4.0),
            color: rgba(0x5ac8_fa14).into(),
            inset: false,
        },
    ]
}

/// Rhythmic ruler tick strip for the seek timeline: every 5th tick is taller
/// and brighter, with both ends fading gently into the stage in both themes.
pub fn seek_ruler_ticks(count: usize) -> View {
    let total = count.max(2);
    view()
        .flex_row()
        .items_end()
        .justify_between()
        .w_full()
        .h(px(5.0))
        .px(px(7.0))
        .pointer_events(PointerEvents::None)
        .accessibility_elements_hidden(true)
        .children((0..total).map(move |idx| {
            let major = idx % 5 == 0;
            let t = idx as f32 / (total - 1) as f32;
            let edge = (t * 5.0).min((1.0 - t) * 5.0).clamp(0.18, 1.0);
            let alpha = if major { 0.48 * edge } else { 0.20 * edge };
            let a_byte = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
            let tint = if major {
                AdaptiveColor::new(rgba(0x1d6f_e800 | a_byte), rgba(0xe8f7_ff00 | a_byte))
            } else {
                AdaptiveColor::new(rgba(0x0506_0800 | a_byte), rgba(0xffff_ff00 | a_byte))
            };
            view()
                .w(px(1.0))
                .h(px(if major { 5.0 } else { 2.5 }))
                .rounded(px(RADIUS_FULL))
                .bg(tint)
        }))
}

// ---- Header Action Buttons & Search Field ---------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionButtonVariant {
    Secondary,
    TintedPrimary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionIconHover {
    Tilt,
    Lift,
    Spin,
}

/// Expressive `CONTROL_LG` (`32px`) action button with translucent tinted-primary
/// or outline-secondary styling, hover icon micro-motion, tactile press shrink,
/// and a spring release pulse that respects `reduce_motion()`.
pub fn action_button(
    label: impl Into<SharedString>,
    test_id: Option<&'static str>,
    variant: ActionButtonVariant,
    icon_hover: ActionIconHover,
    icon: impl IntoElement,
    disabled: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label: SharedString = label.into();
    let disabled = computed(disabled);
    let btn_motion = motion();
    let icon_motion = motion();

    cleanup(move || {
        btn_motion.stop();
        icon_motion.stop();
    });

    let mut icon_wrap = view()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .transition_transform()
        .style_with(move |s| apply_spring_ease(s, spring_bouncy()));

    icon_wrap = match icon_hover {
        ActionIconHover::Tilt => icon_wrap.group_hover(|s| s.scale(1.12).rotate(deg(-6.0))),
        ActionIconHover::Lift => icon_wrap.group_hover(|s| s.scale(1.12).translate_y(px(-1.0))),
        ActionIconHover::Spin => icon_wrap.group_hover(|s| s.rotate(deg(90.0))),
    };

    let mut btn = nsh_base::button()
        .group()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .h(px(tokens::CONTROL_LG))
        .px(px(tokens::SPACE_3 + 2.0))
        .gap(px(6.0))
        .rounded(px(RADIUS_FULL))
        .border(px(tokens::BORDER))
        .text_size(px(tokens::TEXT_MD))
        .cursor_pointer()
        .accessibility_label(Some(label.clone()))
        .disabled(move || disabled.get())
        .transition()
        .style_with(move |s| apply_spring_ease(s, spring_snappy()))
        .focus_visible(|s| {
            s.outline(px(tokens::FOCUS_BORDER))
                .outline_color(glass_accent())
                .border_color(glass_focus_border())
        })
        .disabled_style(|s| {
            s.opacity(0.42)
                .bg(AdaptiveColor::TRANSPARENT)
                .border_color(glass_hairline())
                .text_color(tokens::disabled)
        });

    btn = match variant {
        ActionButtonVariant::TintedPrimary => btn
            .font_weight(FontWeight::MEDIUM)
            .bg(control_active_bg())
            .bg_linear(deg(155.0))
            .gradient_from(AdaptiveColor::new(rgba(0xffff_ff90), rgba(0xffff_ff22)))
            .gradient_to(AdaptiveColor::new(rgba(0x1d6f_e814), rgba(0xffff_ff08)))
            .border_color(control_active_border())
            .text_color(control_fg())
            .shadow(glass_primary_pill_shadow())
            .dark(|s| s.shadow(dark_glass_primary_pill_shadow()))
            .hover(|s| {
                s.bg(control_pressed_bg())
                    .border_color(control_active_border())
                    .text_color(control_fg())
            })
            .active(|s| s.opacity(0.88).scale(0.95)),
        ActionButtonVariant::Secondary => btn
            .bg(glass_subtle_bg())
            .bg_linear(deg(155.0))
            .gradient_from(AdaptiveColor::new(rgba(0xffff_ff78), rgba(0xffff_ff18)))
            .gradient_to(AdaptiveColor::new(rgba(0x0506_0806), rgba(0xffff_ff04)))
            .border_color(glass_border())
            .text_color(control_fg())
            .shadow(glass_pill_shadow())
            .dark(|s| s.shadow(dark_glass_pill_shadow()))
            .hover(|s| {
                s.bg(control_hover_bg())
                    .border_color(glass_border_strong())
                    .text_color(control_fg())
            })
            .active(|s| {
                s.bg(control_pressed_bg())
                    .border_color(control_active_border())
                    .scale(0.95)
            }),
    };

    if let Some(id) = test_id {
        btn = btn.test_id(id);
    }

    btn = btn
        .on_press(move || {
            if !reduce_motion() {
                btn_motion.stop();
                icon_motion.stop();
                let _ = btn_motion.play(action_press_pulse_spec());
                let _ = icon_motion.play(action_icon_pop_spec());
            }
            on_press();
        })
        .child(view().bind_motion(&icon_motion).child(icon_wrap.child(icon)))
        .child(text(label).number_of_lines(1).text_color(control_fg()));

    view()
        .flex_shrink_0()
        .self_center()
        .bind_motion(&btn_motion)
        .child(btn)
}

/// Unified `CONTROL_LG` (`32px`) search field with leading search glyph and a
/// spring-animated clear button when the query is non-empty.
pub fn search_input(
    test_id: &'static str,
    clear_test_id: &'static str,
    placeholder: &'static str,
    accessibility_label: &'static str,
    value: impl Fn() -> SharedString + Copy + 'static,
    on_change: impl Fn(&SharedString) + Clone + 'static,
) -> impl IntoElement {
    let has_text = computed(move || !value().is_empty());
    let clear_mounted = signal(untracked(|| has_text.get()));
    let was_shown = stored(untracked(|| has_text.get()));
    let generation = stored(0u64);
    let clear_motion = motion();

    effect(move || {
        let visible = has_text.get();
        untracked(|| {
            if was_shown.replace(visible) == visible {
                return;
            }
            let current = generation.get().wrapping_add(1);
            generation.replace(current);
            if visible {
                clear_mounted.set(true);
                clear_motion.stop();
                if !reduce_motion() {
                    let _ = clear_motion.play(clear_btn_enter_spec());
                } else {
                    clear_motion.value(MotionChannel::Opacity).set(1.0);
                    clear_motion.value(MotionChannel::Scale).set(1.0);
                }
            } else if reduce_motion() {
                clear_motion.stop();
                clear_mounted.set(false);
            } else {
                clear_motion.stop();
                let _ = clear_motion.play(clear_btn_exit_spec());
                drop(set_timeout(Duration::from_millis(130), move || {
                    if generation.get() == current {
                        clear_mounted.set(false);
                    }
                }));
            }
        });
    });

    cleanup(move || {
        clear_motion.stop();
    });

    let on_clear = on_change.clone();

    view()
        .flex_row()
        .items_center()
        .w_full()
        .h(px(tokens::CONTROL_LG))
        .px(px(tokens::SPACE_3))
        .gap(px(6.0))
        .rounded(px(RADIUS_FULL))
        .border(px(tokens::BORDER))
        .border_color(glass_border())
        .bg(AdaptiveColor::new(rgba(0xffff_ffd4), rgba(0x0a0c_10b4)))
        .bg_linear(deg(180.0))
        .gradient_from(AdaptiveColor::new(rgba(0xffff_ff70), rgba(0xffff_ff0c)))
        .gradient_to(AdaptiveColor::new(rgba(0xeef1_f628), rgba(0xffff_ff02)))
        .shadow(glass_pill_shadow())
        .dark(|s| s.shadow(dark_glass_pill_shadow()))
        .transition_colors()
        .style_with(move |s| apply_spring_ease(s, spring_snappy()))
        .hover(|s| {
            s.bg(AdaptiveColor::new(rgba(0xffff_ffec), rgba(0x1215_1cc8)))
                .border_color(glass_border_strong())
        })
        .focus_within(|s| {
            s.bg(AdaptiveColor::new(rgba(0xffff_ffff), rgba(0x1418_22dc)))
                .border_color(glass_focus_border())
        })
        .child(
            view()
                .flex_shrink_0()
                .text_color(move || {
                    if has_text.get() {
                        tokens::accent()
                    } else {
                        tokens::secondary()
                    }
                })
                .transition_colors()
                .style_with(move |s| apply_spring_ease(s, spring_snappy()))
                .child(om::icon(IconName::Search).size(14.0)),
        )
        .child(
            nsh_base::input()
                .test_id(test_id)
                .label(accessibility_label)
                .placeholder(placeholder)
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .bg(AdaptiveColor::TRANSPARENT)
                .text_size(px(tokens::TEXT_MD))
                .text_color(tokens::foreground)
                .placeholder_color(move || color(tokens::secondary()))
                .caret_color(move || color(tokens::accent()))
                .selection_color(move || color(tokens::text_selection()))
                .value(move || value().to_string())
                .on_change(move |text: &str| on_change(&SharedString::from(text.to_owned()))),
        )
        .child(
            view()
                .flex_shrink_0()
                .pointer_events(move || {
                    if has_text.get() {
                        PointerEvents::Auto
                    } else {
                        PointerEvents::None
                    }
                })
                .bind_motion(&clear_motion)
                .child(when(clear_mounted, move || {
                    let on_clear = on_clear.clone();
                    nsh_base::button()
                        .test_id(clear_test_id)
                        .accessibility_label("清除搜索")
                        .size(px(20.0))
                        .items_center()
                        .justify_center()
                        .rounded(px(RADIUS_FULL))
                        .border(px(tokens::BORDER))
                        .border_color(AdaptiveColor::TRANSPARENT)
                        .bg(AdaptiveColor::TRANSPARENT)
                        .text_color(tokens::secondary)
                        .cursor_pointer()
                        .transition()
                        .style_with(move |s| apply_spring_ease(s, spring_snappy()))
                        .hover(|s| {
                            s.bg(control_hover_bg())
                                .text_color(control_fg())
                                .scale(1.08)
                        })
                        .active(|s| s.bg(control_pressed_bg()).scale(0.90))
                        .focus_visible(|s| s.border_color(tokens::focus_border))
                        .on_press(move || on_clear(&SharedString::from("")))
                        .child(om::icon(IconName::X).size(12.0))
                })),
        )
}

// ---- Floating Liquid Glass Navigation Sidebar -----------------------------

/// Floating Liquid Glass navigation island with a native spring-gliding
/// capsule pill indicator across sections (`nsh_base::tabs` + `View::follow`),
/// preserving keyboard navigation and accessibility roles.
pub fn sidebar(
    accessibility_label: impl Into<SharedString>,
    header: impl IntoElement,
    footer: impl IntoElement,
    sections: impl IntoIterator<Item = impl IntoElement>,
) -> View {
    let list = nsh_base::tabs()
        .orientation(Some(Axis::Vertical))
        .gap(px(2.0))
        .indicator_style(|s| {
            s.left(px(tokens::SPACE_2))
                .right(px(tokens::SPACE_2))
                .rounded(px(RADIUS_FULL))
                .bg(AdaptiveColor::new(rgba(0x1d6f_e814), rgba(0xffff_ff1e)))
                .border(px(tokens::BORDER))
                .border_color(AdaptiveColor::new(rgba(0x1d6f_e830), rgba(0xffff_ff26)))
                .shadow(glass_pill_shadow())
                .dark(|d| d.shadow(dark_glass_pill_shadow()))
        })
        .children(sections);

    view()
        .h_full()
        .flex_shrink_0()
        .pl(px(tokens::SPACE_3))
        .py(px(tokens::SPACE_3))
        .pr(px(tokens::SPACE_1))
        .child(
            view()
                .role(AccessibilityRole::Navigation)
                .label(accessibility_label.into())
                .w(px(216.0))
                .flex_1()
                .min_h(px(0.0))
                .gap(px(tokens::SPACE_2))
                .py(px(tokens::SPACE_3))
                .rounded(px(RADIUS_GLASS))
                .border(px(tokens::BORDER))
                .border_color(glass_border())
                .bg(glass_island_bg())
                .bg_linear(deg(155.0))
                .gradient_from(glass_sheen_from())
                .gradient_via(glass_sheen_via())
                .gradient_to(glass_sheen_to())
                .shadow(glass_island_shadow())
                .dark(|s| s.shadow(dark_glass_island_shadow()))
                .child(header)
                .child(smooth_scroll().flex_1().min_h(px(0.0)).child(list))
                .child(footer),
        )
}

/// A titled section inside [`sidebar`].
pub fn sidebar_section(
    title: impl Into<SharedString>,
    first: bool,
    items: impl IntoIterator<Item = impl IntoElement>,
) -> View {
    view()
        .gap(px(1.0))
        .child(
            text(title.into())
                .px(px(tokens::SPACE_3))
                .pt(px(if first {
                    tokens::SPACE_2
                } else {
                    tokens::SPACE_4
                }))
                .pb(px(tokens::SPACE_1))
                .text_size(px(tokens::TEXT_XS))
                .font_weight(FontWeight::BOLD)
                .text_color(tokens::secondary),
        )
        .children(items)
}

/// One navigation row inside [`sidebar_section`] with tactile press shrink and
/// an icon bounce when entering the selected state.
pub fn sidebar_item(
    label: impl Into<SharedString>,
    icon_name: IconName,
    selected: impl Fn() -> bool + 'static,
    disabled: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label: SharedString = label.into();
    let selected = computed(selected);
    let disabled = computed(disabled);
    let icon_motion = motion();
    let was_selected = stored(untracked(|| selected.get()));

    effect(move || {
        let is_sel = selected.get();
        untracked(|| {
            if !was_selected.replace(is_sel) && is_sel {
                let _ = icon_motion.play(toggle_bounce_spec());
            }
        });
    });

    cleanup(move || {
        icon_motion.stop();
    });

    nsh_base::tab()
        .selected(move || selected.get())
        .disabled(move || disabled.get())
        .accessibility_label(Some(label.clone()))
        .on_press(move |_: &()| on_press())
        .flex_row()
        .items_center()
        .gap(px(tokens::SPACE_2))
        .h(px(30.0))
        .mx(px(tokens::SPACE_2))
        .px(px(tokens::SPACE_3 - 2.0))
        .rounded(px(RADIUS_FULL))
        .cursor_pointer()
        .text_color(tokens::foreground)
        .transition()
        .style_with(move |s| apply_spring_ease(s, spring_snappy()))
        .hover(|s| {
            s.bg(AdaptiveColor::new(rgba(0x0506_080b), rgba(0xffff_ff10)))
                .text_color(tokens::bright)
        })
        .active(|s| {
            s.bg(AdaptiveColor::new(rgba(0x0506_0816), rgba(0xffff_ff1c)))
                .scale(0.97)
        })
        .focus_visible(|s| {
            s.bg(AdaptiveColor::new(rgba(0x0506_080e), rgba(0xffff_ff14)))
                .outline(px(tokens::FOCUS_BORDER))
                .outline_color(glass_accent())
        })
        .selected_style(|s| s.text_color(tokens::bright))
        .disabled_style(|s| {
            s.bg(AdaptiveColor::TRANSPARENT)
                .text_color(tokens::disabled)
        })
        .child(
            view()
                .bind_motion(&icon_motion)
                .text_color(move || {
                    if disabled.get() {
                        tokens::disabled()
                    } else if selected.get() {
                        AdaptiveColor::rgb(0x1d6fe8, 0x7dd3fc)
                    } else {
                        tokens::secondary()
                    }
                })
                .transition_colors()
                .style_with(move |s| apply_spring_ease(s, spring_snappy()))
                .child(om::icon(icon_name)),
        )
        .child(
            text(label)
                .flex_1()
                .number_of_lines(1)
                .text_size(px(tokens::TEXT_MD)),
        )
}

// ---- Rounded Slider -------------------------------------------------------

const SLIDER_RAIL: f32 = 4.0;
const SLIDER_THUMB: f32 = 14.0;
const SLIDER_THUMB_BORDER: f32 = 2.0;

const SLIDER_RANGE_CLASS: &str = "bg-omarchy-accent disabled:bg-foreground/38";
const SLIDER_THUMB_CLASS: &str = "border-bright bg-bright hover:bg-bright \
     active:bg-omarchy-accent focus-visible:bg-omarchy-accent focus-visible:border-bright \
     disabled:border-foreground/38";

/// Pill-tracked, circular-thumb Liquid Glass slider.
pub fn slider() -> nsh_base::SliderElement {
    nsh_base::slider()
        .flex_row()
        .items_center()
        .gap(px(tokens::SPACE_3))
        .w_full()
        .track_style(|s| {
            s.flex_1()
                .h(px(18.0))
                .justify_center()
                .px(px(SLIDER_THUMB / 2.0))
        })
        .indicator_style(|s| {
            s.h(px(SLIDER_RAIL))
                .rounded(px(RADIUS_FULL))
                .bg(AdaptiveColor::new(rgba(0x0506_081e), rgba(0xffff_ff1e)))
        })
        .range_class(SLIDER_RANGE_CLASS)
        .range_style(|s| {
            s.rounded(px(RADIUS_FULL))
                .transition_colors()
                .style_with(|s| apply_spring_ease(s, spring_snappy()))
        })
        .thumb_class(SLIDER_THUMB_CLASS)
        .thumb_style(|s| {
            s.w(px(SLIDER_THUMB))
                .h(px(SLIDER_THUMB))
                .rounded(px(RADIUS_FULL))
                .border(px(SLIDER_THUMB_BORDER))
                .shadow(glass_pill_shadow())
                .transition_colors()
                .style_with(|s| apply_spring_ease(s, spring_snappy()))
        })
}

// ---- Rounded Select -------------------------------------------------------

const SELECT_LIST_MAX_HEIGHT: f32 = 224.0;

fn to_base_items(items: &[om::SelectItem]) -> Vec<nsh_base::SelectItem> {
    items
        .iter()
        .map(|item| {
            let mut base = nsh_base::SelectItem::new(item.value.clone(), item.label.clone())
                .disabled(item.disabled);
            if let Some(group) = &item.group {
                base = base.group(group.clone());
            }
            base
        })
        .collect()
}

/// Compact rounded dropdown select (`CONTROL_SM` trigger, `RADIUS_LG` shadowed
/// popup, `RADIUS_SM` rows) compatible with `om::SelectItem`, with expressive
/// popup entrance/exit, chevron spring rotation, and value-change feedback.
pub fn select<M>(
    items: impl IntoProp<Vec<om::SelectItem>, M>,
    value: impl Fn() -> Option<SharedString> + Clone + 'static,
    placeholder: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on_change: impl Fn(&SharedString) + 'static,
) -> impl IntoElement {
    let items: Prop<Vec<om::SelectItem>> = items.into_prop().into();
    let placeholder: SharedString = placeholder.into();
    let label: SharedString = label.into();

    let shown = {
        let value = value.clone();
        computed(move || {
            let chosen = value()?;
            items.with(|list| {
                list.iter()
                    .find(|item| item.value == chosen)
                    .map(|item| item.label.clone())
            })
        })
    };

    let is_open = signal(false);
    let select_motion = motion();
    let label_motion = motion();
    let prev_label = stored(None::<Option<SharedString>>);

    effect(move || {
        let next = shown.get();
        untracked(|| {
            match prev_label.replace(Some(next.clone())) {
                None => {}
                Some(prev) if prev == next => {}
                Some(_) => {
                    if !reduce_motion() {
                        label_motion.value(MotionChannel::Opacity).set(0.0);
                        label_motion.value(MotionChannel::TranslateY).set(10.0);
                    }
                    let _ = label_motion.play(value_label_enter_spec());
                    let _ = select_motion.play(confirm_pulse_spec());
                }
            }
        });
    });

    let trigger_placeholder = placeholder.clone();
    let trigger = view()
        .flex_row()
        .items_center()
        .gap(px(tokens::SPACE_2))
        .h(px(tokens::CONTROL_SM + 2.0))
        .px(px(tokens::SPACE_3 - 2.0))
        .rounded(px(RADIUS_FULL))
        .border_1()
        .border_color(glass_border())
        .bg(AdaptiveColor::new(rgba(0xffff_ffd8), rgba(0xffff_ff0e)))
        .shadow(glass_pill_shadow())
        .dark(|s| s.shadow(dark_glass_pill_shadow()))
        .text_size(px(tokens::TEXT_SM))
        .cursor_pointer()
        .transition()
        .style_with(move |s| apply_spring_ease(s, spring_snappy()))
        .hover(|s| {
            s.bg(AdaptiveColor::new(rgba(0xffff_fff2), rgba(0xffff_ff1a)))
                .border_color(glass_border_strong())
        })
        .active(|s| {
            s.bg(AdaptiveColor::new(rgba(0xeef1_f6f0), rgba(0xffff_ff26)))
                .scale(0.96)
        })
        .focus_visible(|s| s.border_color(glass_accent()))
        .expanded(|s| s.border_color(glass_accent()))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .bind_motion(&label_motion)
                .child(
                    text(move || shown.get().unwrap_or_else(|| trigger_placeholder.clone()))
                        .number_of_lines(1)
                        .text_color(move || {
                            if shown.get().is_some() {
                                tokens::foreground()
                            } else {
                                tokens::secondary()
                            }
                        }),
                ),
        )
        .child(
            om::icon(IconName::ChevronDown)
                .size(14.0)
                .text_color(move || {
                    if is_open.get() {
                        tokens::accent()
                    } else {
                        tokens::secondary()
                    }
                })
                .rotate(move || deg(if is_open.get() { 180.0 } else { 0.0 }))
                .transition()
                .style_with(move |s| apply_spring_ease(s, spring_bouncy())),
        );

    let item_classes: SharedString = format!(
        "{} focus:translate-x-1 {}",
        tokens::classes::HIGHLIGHT,
        tokens::classes::DISABLED
    )
    .into();

    let select_el = nsh_base::select()
        .w_full()
        .offset(px(tokens::SPACE_1))
        .cover(false)
        .popup_style(|s| {
            s.p(px(tokens::SPACE_1 + 2.0))
                .rounded(px(RADIUS_XL))
                .border_1()
                .border_color(glass_border_strong())
                .bg(glass_popover_bg())
                .bg_linear(deg(160.0))
                .gradient_from(glass_sheen_from())
                .gradient_to(glass_sheen_to())
                .text_color(tokens::foreground)
                .shadow(popover_shadow())
                .dark(|d| d.shadow(dark_popover_shadow()))
                .transition_all()
                .duration(motion_duration(220.0))
                .ease_bezier(0.34, 1.56, 0.64, 1.0)
        })
        .popup_starting_style(|s| s.opacity(0.0).scale(0.9).translate_y(px(6.0)))
        .popup_ending_style(|s| {
            s.opacity(0.0)
                .scale(0.92)
                .translate_y(px(4.0))
                .duration(motion_duration(140.0))
                .ease_in()
        })
        .list_style(|s| s.max_h(px(SELECT_LIST_MAX_HEIGHT)))
        .item_class(item_classes)
        .item_style(|s| {
            s.flex_row()
                .items_center()
                .h(px(tokens::CONTROL_MD))
                .px(px(tokens::SPACE_2))
                .rounded(px(RADIUS_SM))
                .text_size(px(tokens::TEXT_MD))
                .text_color(tokens::foreground)
                .transition()
                .style_with(|s| apply_spring_ease(s, spring_snappy()))
                .selected(|s| {
                    s.bg(tokens::selected_fill)
                        .text_color(tokens::bright)
                        .translate_x(px(2.0))
                })
        })
        .group_style(|s| {
            s.px(px(tokens::SPACE_2))
                .pt(px(tokens::SPACE_2))
                .pb(px(tokens::SPACE_1))
                .text_size(px(tokens::TEXT_XS))
                .text_color(tokens::secondary)
        })
        .empty(
            text("无匹配选项")
                .px(px(tokens::SPACE_2))
                .py(px(tokens::SPACE_2))
                .text_size(px(tokens::TEXT_MD))
                .text_color(tokens::secondary),
        )
        .trigger(trigger)
        .items(move || items.with(|list| to_base_items(list)))
        .value(move || SelectValue::Controlled(value()))
        .placeholder(Some(placeholder))
        .accessibility_label(Some(label))
        .on_open_change(move |ev: &SelectEvent| {
            if let SelectEvent::OpenChange(next, _) = ev {
                is_open.set(*next);
            }
        })
        .on_change(move |next: &Option<SharedString>| {
            if let Some(next) = next {
                on_change(next);
            }
        });

    view()
        .w_full()
        .bind_motion(&select_motion)
        .child(select_el)
}

// ---- Rounded Shortcut Keycaps ---------------------------------------------

/// A keyboard shortcut chord rendered with `RADIUS_SM` keycaps.
pub fn shortcut(keys: impl Into<SharedString>) -> View {
    let keys = keys.into();
    let parts: Vec<SharedString> = om::shortcut_label(&keys)
        .split('-')
        .filter(|k| !k.is_empty())
        .map(|k| SharedString::from(k.to_owned()))
        .collect();
    let spoken = SharedString::from(parts.join(" "));

    view()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(tokens::SPACE_1))
        .accessible(true)
        .label(spoken)
        .children(parts.into_iter().map(|key| {
            view()
                .flex_row()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .h(px(20.0))
                .min_w(px(20.0))
                .px(px(6.0))
                .rounded(px(RADIUS_SM))
                .border_1()
                .border_color(glass_border())
                .bg(glass_subtle_bg())
                .role(AccessibilityRole::KeyboardKey)
                .child(
                    text(key)
                        .font_family(tokens::font_mono)
                        .text_size(px(tokens::TEXT_XS))
                        .text_color(tokens::foreground),
                )
        }))
}

// ---- Rounded Toaster ------------------------------------------------------

const TOAST_TIMEOUT: Duration = Duration::from_secs(6);
const TOAST_VISIBLE: usize = 3;
const TOAST_WIDTH: f32 = 340.0;
const TOAST_TICK: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToastKind {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

impl ToastKind {
    fn color(self) -> AdaptiveColor {
        match self {
            ToastKind::Info => tokens::accent(),
            ToastKind::Success => tokens::success(),
            ToastKind::Warning => tokens::warning(),
            ToastKind::Error => tokens::danger(),
        }
    }

    fn icon(self) -> IconName {
        match self {
            ToastKind::Info => IconName::Info,
            ToastKind::Success => IconName::CircleCheck,
            ToastKind::Warning => IconName::TriangleAlert,
            ToastKind::Error => IconName::CircleAlert,
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Toast {
    title: SharedString,
    description: Option<SharedString>,
    kind: ToastKind,
}

impl Toast {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            description: None,
            kind: ToastKind::Info,
        }
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn info(self) -> Self {
        Self {
            kind: ToastKind::Info,
            ..self
        }
    }

    pub fn success(self) -> Self {
        Self {
            kind: ToastKind::Success,
            ..self
        }
    }

    pub fn warning(self) -> Self {
        Self {
            kind: ToastKind::Warning,
            ..self
        }
    }

    pub fn error(self) -> Self {
        Self {
            kind: ToastKind::Error,
            ..self
        }
    }

    fn resolved_timeout(&self) -> Option<Duration> {
        match self.kind {
            ToastKind::Error => None,
            _ => Some(TOAST_TIMEOUT),
        }
    }
}

type ShownToast = (u64, Toast, ToastTransitionStatus);

#[derive(Clone, Copy)]
struct ToasterStore {
    manager: Stored<ToastManager<u64, Toast>>,
    shown: Signal<Vec<ShownToast>>,
    next: Stored<u64>,
    ticking: Stored<bool>,
    state: ToastStackState,
    owner: Owner,
}

fn toast_motion() -> ToastMotion {
    ToastMotion {
        duration: Duration::from_millis(tokens::DURATION_BASE as u64),
        exit_duration: Duration::from_millis(tokens::DURATION_BASE as u64),
        collapsed_peek: px(tokens::SPACE_2),
        expanded_gap: px(tokens::SPACE_2),
        ..ToastMotion::sonner()
    }
}

impl ToasterStore {
    fn new() -> Self {
        Self {
            manager: stored(ToastManager::new(toast_motion())),
            shown: signal(Vec::new()),
            next: stored(0),
            ticking: stored(false),
            state: ToastStackState::new(),
            owner: Owner::current(),
        }
    }

    fn show(&self, message: Toast) {
        let id = self.next.with(|n| {
            *n += 1;
            *n
        });
        let options = ToastOptions::timeout(message.resolved_timeout());
        self.manager.with(|m| m.push(id, message, options, now()));
        self.sync();
        self.tick_while_mounted();
    }

    fn dismiss(&self, id: u64) {
        if self.manager.with(|m| m.dismiss(&id, now())) {
            self.sync();
        }
    }

    fn dismiss_newest(&self) {
        let newest = self.manager.with(|m| {
            m.iter()
                .rev()
                .find(|(_, _, status)| *status != ToastTransitionStatus::Ending)
                .map(|(id, _, _)| *id)
        });
        if let Some(id) = newest {
            self.dismiss(id);
        }
    }

    fn sync(&self) {
        let shown = self.manager.with(|m| {
            m.visible(TOAST_VISIBLE)
                .map(|(id, msg, status)| (*id, msg.clone(), status))
                .collect::<Vec<_>>()
        });
        self.shown.set(shown);
    }

    fn tick_while_mounted(&self) {
        if self.ticking.replace(true) {
            return;
        }
        let this = *self;
        self.owner.run(move || {
            drop(spawn(async move {
                loop {
                    timer(TOAST_TICK).await;
                    let paused = untracked(|| this.state.is_expanded());
                    let advanced = this.manager.with(|m| m.advance(now(), paused));
                    if advanced.changed {
                        this.sync();
                    }
                    if this.manager.with(|m| m.is_empty()) {
                        this.ticking.replace(false);
                        break;
                    }
                }
            }));
        });
    }

    fn view(self) -> impl IntoElement {
        let this = self;
        overlay()
            .right(px(tokens::SPACE_4))
            .bottom(px(tokens::SPACE_4))
            .w(px(TOAST_WIDTH))
            .max_w(relative(1.0))
            .child(
                toast_stack()
                    .placement(Anchor::BottomRight)
                    .motion(toast_motion())
                    .state(self.state)
                    .on_cancel(move || this.dismiss_newest())
                    .w_full()
                    .child(each(
                        self.shown,
                        |(id, _, _): &ShownToast| *id,
                        move |item, _| notice_view(this, item),
                    )),
            )
    }
}

fn notice_view(store: ToasterStore, item: ReadSignal<ShownToast>) -> impl IntoElement {
    let (id, message, _) = item.get_untracked();
    let Toast {
        title,
        description,
        kind,
    } = message;
    let spoken: SharedString = match &description {
        Some(d) => format!("{title}. {d}").into(),
        None => title.clone(),
    };

    nsh_base::toast()
        .transition_status(move || item.get().2)
        .accessibility_label(Some(spoken))
        .on_dismiss_request(move || store.dismiss(id))
        .flex_row()
        .w_full()
        .rounded(px(RADIUS_XL))
        .border(px(tokens::BORDER))
        .border_color(glass_border_strong())
        .bg(glass_popover_bg())
        .bg_linear(deg(155.0))
        .gradient_from(glass_sheen_from())
        .gradient_to(glass_sheen_to())
        .text_color(tokens::foreground)
        .shadow(floating_shadow())
        .dark(|s| s.shadow(dark_floating_shadow()))
        .transition_all()
        .style_with(|s| apply_spring_ease(s, spring_snappy()))
        .starting_class("opacity-0 translate-y-2")
        .ending_class("opacity-0 translate-x-4")
        .swiping_class("transition-none")
        .child(
            view()
                .pl(px(tokens::SPACE_3))
                .pt(px(tokens::SPACE_3 + 2.0))
                .child(
                    om::icon(kind.icon())
                        .size(16.0)
                        .text_color(move || kind.color()),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(tokens::SPACE_1))
                .py(px(tokens::SPACE_3))
                .pl(px(tokens::SPACE_2))
                .child(
                    text(title)
                        .text_size(px(tokens::TEXT_MD))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens::bright),
                )
                .child(description.map(|d| {
                    text(d)
                        .text_size(px(tokens::TEXT_SM))
                        .text_color(tokens::secondary)
                })),
        )
        .child(
            view().p(px(tokens::SPACE_1)).child(
                nsh_base::button()
                    .on_press(move || store.dismiss(id))
                    .accessibility_label("关闭通知")
                    .w(px(tokens::CONTROL_SM))
                    .h(px(tokens::CONTROL_SM))
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_SM))
                    .border(px(tokens::BORDER))
                    .border_color(AdaptiveColor::TRANSPARENT)
                    .transition_colors()
                    .style_with(|s| apply_spring_ease(s, spring_snappy()))
                    .hover(|s| s.bg(control_hover_bg()))
                    .active(|s| s.bg(control_pressed_bg()))
                    .focus_visible(|s| s.border_color(tokens::focus_border))
                    .child(
                        om::icon(IconName::X)
                            .size(14.0)
                            .text_color(control_fg()),
                    ),
            ),
        )
}

thread_local! {
    static TOAST_STORE: Cell<Option<ToasterStore>> = const { Cell::new(None) };
    static PENDING_TOASTS: RefCell<Vec<Toast>> = const { RefCell::new(Vec::new()) };
}

pub fn toast(message: Toast) {
    match TOAST_STORE.get() {
        Some(store) => store.show(message),
        None => PENDING_TOASTS.with_borrow_mut(|p| p.push(message)),
    }
}

pub fn toaster() -> impl IntoElement {
    let store = ToasterStore::new();
    TOAST_STORE.set(Some(store));
    for message in PENDING_TOASTS.take() {
        store.show(message);
    }
    cleanup(move || {
        let _ = TOAST_STORE.try_with(|s| s.set(None));
        let _ = PENDING_TOASTS.try_with(|p| p.borrow_mut().clear());
    });
    store.view()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_stagger_delay_cascades_by_direction_and_caps_large_libraries() {
        assert_eq!(card_stagger_delay_ms(0, 1, DepthDirection::Forward), 0.0);
        assert_eq!(card_stagger_delay_ms(0, 2, DepthDirection::Forward), 0.0);
        assert_eq!(
            card_stagger_delay_ms(1, 2, DepthDirection::Forward),
            CARD_STAGGER_STEP_MS
        );
        assert_eq!(
            card_stagger_delay_ms(0, 2, DepthDirection::Backward),
            CARD_STAGGER_STEP_MS
        );
        assert_eq!(card_stagger_delay_ms(1, 2, DepthDirection::Backward), 0.0);

        // Large libraries cap stagger to the first MAX_STAGGER_CARDS visible items.
        assert_eq!(
            card_stagger_delay_ms(MAX_STAGGER_CARDS - 1, 50, DepthDirection::Forward),
            (MAX_STAGGER_CARDS - 1) as f32 * CARD_STAGGER_STEP_MS
        );
        assert_eq!(
            card_stagger_delay_ms(MAX_STAGGER_CARDS, 50, DepthDirection::Forward),
            0.0
        );
        assert_eq!(
            card_stagger_delay_ms(0, 50, DepthDirection::Backward),
            (MAX_STAGGER_CARDS - 1) as f32 * CARD_STAGGER_STEP_MS
        );
        assert_eq!(
            card_stagger_delay_ms(MAX_STAGGER_CARDS - 1, 50, DepthDirection::Backward),
            0.0
        );
        assert_eq!(
            card_stagger_delay_ms(MAX_STAGGER_CARDS, 50, DepthDirection::Backward),
            0.0
        );
    }

    #[test]
    fn exp_damp_converges_smoothly_without_overshoot_or_jump() {
        let mut x = 0.0_f32;
        let target = 500.0_f32;
        for _ in 0..10 {
            let next = exp_damp(x, target, MOUSE_DAMP_RATE, 1.0 / 60.0);
            assert!(next > x && next < target, "step should move monotonically: {x} -> {next}");
            x = next;
        }
        assert_eq!(exp_damp(42.0, 100.0, MOUSE_DAMP_RATE, 0.0), 42.0);
    }

    #[test]
    fn glass_shadows_are_strictly_two_layers_neutral_plus_faint_cool() {
        for layers in [
            glass_island_shadow(),
            dark_glass_island_shadow(),
            glass_card_shadow(),
            dark_glass_card_shadow(),
            card_hover_shadow(),
            glass_pill_shadow(),
            dark_glass_pill_shadow(),
            glass_primary_pill_shadow(),
            dark_glass_primary_pill_shadow(),
            glass_dock_shadow(),
            floating_shadow(),
            dark_floating_shadow(),
            popover_shadow(),
            dark_popover_shadow(),
        ] {
            assert_eq!(layers.len(), 2);
            assert!(!layers[0].inset && !layers[1].inset);
            // Layer 1 is pure neutral black ambient (RGB == 0x000000).
            assert_eq!(layers[0].color.0 >> 8, 0x000000);
            // Layer 2 is very faint cool transmitted shadow (blue > red, low alpha).
            let c = layers[1].color.0;
            let (r, _g, b, a) = ((c >> 24) & 0xff, (c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff);
            assert!(b > r, "transmitted shadow should be cool-tinted");
            assert!(a <= 0x20, "cool transmitted shadow must stay faint, got alpha={a:#x}");
        }
    }

    #[test]
    fn dual_mode_liquid_glass_tokens_adapt_for_light_and_dark_stages() {
        assert_eq!(glass_canvas().light, rgb(0xf8f9fb).to_hsla());
        assert_eq!(glass_canvas().dark, rgb(0x050608).to_hsla());
        assert_eq!(glass_accent().light, rgb(0x1d6fe8).to_hsla());
        assert_eq!(glass_accent().dark, rgb(0x2e9bff).to_hsla());
        assert_eq!(glass_accent_bright().light, rgb(0x2e9bff).to_hsla());
        assert_eq!(glass_accent_bright().dark, rgb(0x7dd3fc).to_hsla());
        assert_eq!(glass_accent_text().light, rgb(0x0f4fb8).to_hsla());
        assert_eq!(glass_accent_text().dark, rgb(0xe8f7ff).to_hsla());

        for surface in [
            glass_island_bg(),
            glass_card_bg(),
            glass_dock_bg(),
            glass_popover_bg(),
            glass_inset_bg(),
        ] {
            assert!(surface.light.l > 0.9, "light glass surface should be luminous white");
            assert!(surface.dark.l < 0.15, "dark glass surface should be smoked deep dark");
        }
        for border in [glass_border(), glass_border_strong(), glass_hairline()] {
            assert!(border.light.l < 0.1, "light glass border should be dark-tinted");
            assert!(border.dark.l > 0.9, "dark glass border should be light-tinted");
        }
        for helper in [
            glass_sheen_from(),
            glass_sheen_via(),
            glass_sheen_to(),
            glass_subtle_bg(),
            glass_focus_border(),
        ] {
            assert_ne!(helper.light, helper.dark, "optical helper must adapt across Light and Dark");
        }
    }

    #[test]
    fn control_buttons_are_white_in_dark_mode_and_black_in_light_mode() {
        let dark_white = rgb(0xffffff).to_hsla();
        let light_black = rgb(0x050608).to_hsla();

        assert_eq!(control_fg().dark, dark_white);
        assert_eq!(control_fg().light, light_black);
        for surface in [control_hover_bg(), control_pressed_bg(), control_active_bg()] {
            assert!(surface.dark.a < 0.25, "dark control surface must stay translucent");
            assert!(surface.light.a < 0.25, "light control surface must stay translucent");
        }
    }

    #[test]
    fn player_scrim_tokens_adapt_for_light_and_dark_modes_to_transparent() {
        let strong = player_scrim_strong();
        let mid = player_scrim_mid();
        let clear = player_scrim_clear();

        for stop in [strong, mid, clear] {
            assert!(stop.light.l > 0.9, "light player scrim must stay pure cold white");
            assert!(stop.dark.l < 0.1, "dark player scrim must stay deep black");
            assert_ne!(stop.light, stop.dark, "player scrim must adapt across Light and Dark");
        }

        assert!(strong.light.a > mid.light.a && mid.light.a > clear.light.a);
        assert!(strong.dark.a > mid.dark.a && mid.dark.a > clear.dark.a);
        assert_eq!(clear.light.a, 0.0);
        assert_eq!(clear.dark.a, 0.0);
    }
}
