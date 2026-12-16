//! Vetra — Local video player with a fixed Apple Dark Liquid Glass interface
//! built on NSH and `libmpv`.

pub mod icons;
pub mod library;
pub mod mpv;
#[cfg(target_os = "linux")]
pub mod platform_linux;
pub mod player_bridge;
pub mod settings;
pub mod state;
pub mod ui;

use std::path::Path;

use icons::{MediaGlyph, brand_logo_svg, glyph_button, media_svg, primary_glyph_button};
use library::{Media, clock, thumbnail_key};
use nsh_core::{
    RevealOptions, ScrollAlignment,
    desktop::{TitleBarOptions, TitleBarStyle, WindowAttributes, WindowMode},
    element::{
        ListLayout, Position,
        desktop::{current_window, window as app_window},
        virtual_list,
    },
    prelude::*,
};
use nsh_omarchy::{self as om, IconName, SelectItem, SliderValue, tokens};
use serde_json::json;
use state::{AppRoute, HubPage, LibraryTab, VetraController, current_config};

#[native_module("vetra/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

#[cfg(target_os = "linux")]
#[native_components(linux)]
pub fn register_linux_components(components: &nsh_platform_linux::Components) {
    platform_linux::register_components(components);
}

#[component]
pub fn App() -> impl IntoElement {
    let cfg = current_config();
    app_window()
        .id("main")
        .title("Vetra")
        .default_size(size(px(1240.0), px(820.0)))
        .content(move || build_window_content(cfg.clone()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MainDomain {
    Library,
    Player,
    Settings,
}

impl MainDomain {
    fn from_route(route: AppRoute) -> Self {
        match route {
            AppRoute::FocusedPlayer | AppRoute::Hub(HubPage::Player) => Self::Player,
            AppRoute::Hub(HubPage::Settings) => Self::Settings,
            AppRoute::Hub(HubPage::Library(_)) => Self::Library,
        }
    }

    fn order(self) -> usize {
        match self {
            Self::Library => 0,
            Self::Player => 1,
            Self::Settings => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlayerChrome {
    Hub,
    Focused,
}

fn build_window_content(cfg: state::LaunchConfig) -> impl IntoElement {
    // Lock Vetra permanently to the fixed Apple Dark Liquid Glass palette.
    ui::init_liquid_glass_theme();

    let win = current_window();
    let mut title_bar_opts = TitleBarOptions::default();
    title_bar_opts.style = TitleBarStyle::Hidden;
    title_bar_opts.height = Some(px(48.0));
    let mut win_attrs = WindowAttributes::default();
    win_attrs.title_bar = Some(title_bar_opts);
    win.set(win_attrs);

    let ctrl = VetraController::new(cfg, win.clone());

    {
        let ctrl_close = ctrl.clone();
        win.on_close_press(move |_| {
            ctrl_close.shutdown();
        });
    }
    {
        let ctrl_mode = ctrl.clone();
        win.on_mode_change(move |mode, _minimized| {
            let is_fs = mode == WindowMode::FullScreen;
            if ctrl_mode.fullscreen.get_untracked() != is_fs {
                ctrl_mode.fullscreen.set(is_fs);
            }
        });
    }

    bind_shortcuts(&ctrl);

    let ctrl_drop = ctrl.clone();
    let ctrl_shell = ctrl.clone();
    let ctrl_focused = ctrl.clone();
    let ctrl_hub = ctrl.clone();
    let ctrl_preview = ctrl;

    let is_focused = computed(move || ctrl_shell.route.get() == AppRoute::FocusedPlayer);

    view()
        .relative()
        .flex_1()
        .bg(ui::glass_canvas())
        .text_color(tokens::foreground)
        .on_file_drop(move |ev: &FileDropEvent| {
            ctrl_drop.handle_file_drop(&ev.uris);
        })
        .child(dynamic(move || {
            if is_focused.get() {
                build_focused_player_shell(ctrl_focused.clone()).into_element()
            } else {
                build_hub_shell(ctrl_hub.clone()).into_element()
            }
        }))
        .child(when(
            move || {
                ctrl_preview.preview_visible.get() && ctrl_preview.route.get().is_player_active()
            },
            move || build_seek_preview_overlay(ctrl_preview.clone()),
        ))
        .child(ui::toaster())
}

fn build_focused_player_shell(ctrl: VetraController) -> impl IntoElement {
    build_player_view(ctrl, PlayerChrome::Focused)
}

fn build_hub_shell(ctrl: VetraController) -> impl IntoElement {
    let ctrl_backdrop = ctrl.clone();
    let ctrl_title = ctrl.clone();
    let ctrl_side = ctrl.clone();
    let ctrl_domain_key = ctrl.clone();
    let ctrl_main = ctrl.clone();
    let ctrl_mini_open = ctrl.clone();
    let ctrl_mini = ctrl.clone();

    let mini_open = computed(move || {
        ctrl_mini_open.current.get().is_some() && !ctrl_mini_open.route.get().is_player_active()
    });
    let ctrl_main_keep = ctrl_main.clone();
    let ctrl_main_other = ctrl_main;

    view()
        .relative()
        .flex_1()
        .min_h(px(0.0))
        .child(when(
            move || !ctrl_backdrop.fullscreen.get(),
            ui::ambient_backdrop,
        ))
        .child(when(
            move || !ctrl_title.fullscreen.get(),
            move || build_title_bar(ctrl_title.clone()),
        ))
        .child(
            view()
                .flex_1()
                .flex_row()
                .min_h(px(0.0))
                .child(when(
                    move || !ctrl_side.fullscreen.get(),
                    move || build_sidebar(ctrl_side.clone()),
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .child(ui::depth_page_stage_keep_alive(
                            move || MainDomain::from_route(ctrl_domain_key.route.get()),
                            MainDomain::Library,
                            move |prev, next| {
                                if next.order() >= prev.order() {
                                    ui::DepthDirection::Forward
                                } else {
                                    ui::DepthDirection::Backward
                                }
                            },
                            move || build_library_view(ctrl_main_keep.clone()).into_element(),
                            move |domain| match domain {
                                MainDomain::Player => build_player_view(
                                    ctrl_main_other.clone(),
                                    PlayerChrome::Hub,
                                )
                                .into_element(),
                                MainDomain::Settings => {
                                    build_settings_view(ctrl_main_other.clone()).into_element()
                                }
                                MainDomain::Library => view().into_element(),
                            },
                        ))
                        .child(ui::vertical_reveal_slide(mini_open, move || {
                            build_mini_player(ctrl_mini.clone())
                        })),
                ),
        )
        .child({
            let c_title = ctrl.clone();
            let c_open = ctrl.clone();
            let c_close = ctrl.clone();
            let c_act = ctrl;
            om::alert_dialog(
                move || {
                    SharedString::from(format!(
                        "从媒体库移除 {} 个视频？",
                        c_title.selected_paths.get().len()
                    ))
                },
                "确认移除",
            )
            .open(move || Some(c_open.confirm_batch_remove.get()))
            .description("仅从 Vetra 媒体库移除，本地磁盘上的原视频文件不会被删除。")
            .cancel_label("取消")
            .danger()
            .on_open_change(move |open: &bool| {
                if !*open {
                    c_close.confirm_batch_remove.set(false);
                }
            })
            .on_action(move || {
                c_act.remove_selected_from_library();
            })
        })
}

fn bind_shortcuts(ctrl: &VetraController) {
    let c = ctrl.clone();
    on_key("mod+o", move |_| c.pick_media(false));

    let c = ctrl.clone();
    on_key("shift+mod+o", move |_| c.pick_media(true));

    let c = ctrl.clone();
    on_key("space", move |_| c.toggle_play_from_key());

    let c = ctrl.clone();
    on_key("k", move |_| c.toggle_play_from_key());

    let c = ctrl.clone();
    on_key("left", move |_| c.seek_by(-5.0));

    let c = ctrl.clone();
    on_key("right", move |_| c.seek_by(5.0));

    let c = ctrl.clone();
    on_key("up", move |_| {
        let v = c.player_state.get_untracked().volume;
        c.set_volume(v + 5.0);
    });

    let c = ctrl.clone();
    on_key("down", move |_| {
        let v = c.player_state.get_untracked().volume;
        c.set_volume(v - 5.0);
    });

    let c = ctrl.clone();
    on_key("m", move |_| c.cycle_mute());

    let c = ctrl.clone();
    on_key("s", move |_| c.take_screenshot());

    // F11 is handled natively by NSH on Linux/Windows (`on_mode_change` syncs `fullscreen`);
    // bind `F` as the single-key fullscreen toggle.
    let c = ctrl.clone();
    on_key("f", move |_| c.toggle_fullscreen());

    let c = ctrl.clone();
    on_key("escape", move |_| {
        if c.confirm_batch_remove.get_untracked() {
            c.confirm_batch_remove.set(false);
        } else if c.manage_mode.get_untracked() {
            c.exit_manage_mode();
        } else if c.fullscreen.get_untracked() {
            c.toggle_fullscreen();
        } else {
            match c.route.get_untracked() {
                AppRoute::FocusedPlayer => {
                    if c.tracks_visible.get_untracked() {
                        c.tracks_visible.set(false);
                    } else if c.queue_visible.get_untracked() {
                        c.queue_visible.set(false);
                    }
                }
                AppRoute::Hub(
                    HubPage::Player
                    | HubPage::Settings
                    | HubPage::Library(LibraryTab::Recent | LibraryTab::Favorites),
                ) => {
                    c.back_to_library();
                }
                AppRoute::Hub(HubPage::Library(LibraryTab::All)) => {}
            }
        }
    });
}

// ---- TitleBar & Sidebar ---------------------------------------------------

fn build_window_controls(ctrl: VetraController) -> impl IntoElement {
    let ctrl_min = ctrl.clone();
    let ctrl_max = ctrl.clone();
    let ctrl_close = ctrl;

    view()
        .flex_row()
        .items_center()
        .gap(px(tokens::SPACE_1))
        .child(glyph_button(
            || MediaGlyph::WindowMin,
            "最小化",
            || false,
            || false,
            move || ctrl_min.minimize_window(),
        ))
        .child(glyph_button(
            || MediaGlyph::Maximize,
            "最大化",
            || false,
            || false,
            move || ctrl_max.toggle_maximize(),
        ))
        .child(
            om::icon_button(IconName::X, "关闭窗口")
                .small()
                .rounded(px(ui::RADIUS_FULL))
                .text_color(ui::control_fg())
                .self_center()
                .on_press(move || ctrl_close.close_window()),
        )
}

fn build_title_bar(ctrl: VetraController) -> impl IntoElement {
    let ctrl_controls = ctrl.clone();

    om::title_bar()
        .bg(AdaptiveColor::TRANSPARENT)
        .border_color(ui::glass_hairline())
        .title(move || {
            if let Some(curr) = ctrl.current.get() {
                return SharedString::from(format!("Vetra — {}", curr.title));
            }
            SharedString::from("Vetra")
        })
        .child(view().flex_1())
        .child(build_window_controls(ctrl_controls))
}

fn build_sidebar(ctrl: VetraController) -> impl IntoElement {
    let ctrl_count = ctrl.clone();
    let route = ctrl.route;

    let nav_item = |target: HubPage, label: &'static str, icon: IconName| {
        let c_nav = ctrl.clone();
        ui::sidebar_item(
            label,
            icon,
            move || route.get() == AppRoute::Hub(target),
            || false,
            move || c_nav.navigate_hub(target),
        )
        .into_element()
    };

    let header = view()
        .flex_row()
        .items_center()
        .gap(px(tokens::SPACE_2))
        .px(px(tokens::SPACE_3))
        .py(px(tokens::SPACE_1))
        .child(
            view()
                .size(px(34.0))
                .items_center()
                .justify_center()
                .child(brand_logo_svg(34.0)),
        )
        .child(
            view()
                .gap(px(2.0))
                .child(
                    text("Vetra")
                        .text_size(px(tokens::TEXT_LG))
                        .font_weight(FontWeight::BOLD)
                        .text_color(tokens::bright),
                )
                .child(om::caption("你的放映室")),
        );

    let footer = view()
        .px(px(tokens::SPACE_3))
        .pt(px(tokens::SPACE_2))
        .border_t(px(tokens::BORDER))
        .border_color(ui::glass_hairline())
        .child(
            text(move || format!("{} 个本地视频", ctrl_count.items.get().len()))
                .text_size(px(tokens::TEXT_XS))
                .font_family(tokens::font_mono)
                .tabular_nums()
                .text_color(tokens::secondary),
        );

    ui::sidebar(
        "主导航",
        header,
        footer,
        [
            ui::sidebar_section(
                "媒体库",
                true,
                [
                    nav_item(HubPage::Library(LibraryTab::All), "视频库", IconName::Folder),
                    nav_item(
                        HubPage::Library(LibraryTab::Recent),
                        "最近播放",
                        IconName::Calendar,
                    ),
                    nav_item(
                        HubPage::Library(LibraryTab::Favorites),
                        "收藏",
                        IconName::Heart,
                    ),
                ],
            ),
            ui::sidebar_section(
                "系统",
                false,
                [nav_item(HubPage::Settings, "设置", IconName::Settings)],
            ),
        ],
    )
}

// ---- Library / Recent / Favorites View ------------------------------------

type LibraryGridStageKey = (u64, LibraryTab, Option<ui::DepthDirection>);

#[derive(Clone, Copy)]
struct CardMotionCtx {
    epoch: u64,
    grid_stage_key: Signal<LibraryGridStageKey>,
    stagger_pulse: Signal<(u64, ui::DepthDirection)>,
    mount_dir: Option<ui::DepthDirection>,
    index: usize,
    total: usize,
}

fn build_library_view(ctrl: VetraController) -> impl IntoElement {
    let query_sig = ctrl.query;
    let ctrl_tab = ctrl.clone();
    let ctrl_open = ctrl.clone();
    let ctrl_folder = ctrl.clone();
    let ctrl_busy = ctrl.clone();
    let ctrl_content = ctrl.clone();

    let initial_tab = ctrl
        .route
        .get_untracked()
        .library_tab()
        .unwrap_or(LibraryTab::All);
    let active_tab = signal(initial_tab);
    let grid_stage_key = signal((0u64, initial_tab, None::<ui::DepthDirection>));
    let card_stagger_pulse = signal((0u64, ui::DepthDirection::Forward));
    let header_scrolled = signal(false);
    let busy_open = computed(move || ctrl_busy.busy.get());

    let initial_paths: Vec<String> = untracked(|| {
        ctrl.filtered_items_for(initial_tab)
            .into_iter()
            .map(|m| m.path)
            .collect()
    });
    let last_rendered_paths = stored(initial_paths);

    let tab_direction = |prev: &LibraryTab, next: &LibraryTab| {
        if next.order() >= prev.order() {
            ui::DepthDirection::Forward
        } else {
            ui::DepthDirection::Backward
        }
    };

    // Track library tab switches atomically alongside the rendered video list:
    // - Leaving the Library domain for Player/Settings freezes this outgoing view on its last tab.
    // - Switching between tabs with identical non-empty video lists keeps the card grid & covers
    //   mounted in place (zero duplicate-cover jitter) and pulses a single-layer directional card
    //   stagger so the cards still glide fluidly with the headings.
    effect(move || {
        let route = ctrl_tab.route.get();
        let _query = ctrl_tab.query.get();
        let _items = ctrl_tab.items.get();
        if let Some(next_tab) = route.library_tab() {
            let next_paths: Vec<String> = untracked(|| {
                ctrl_tab
                    .filtered_items_for(next_tab)
                    .into_iter()
                    .map(|m| m.path)
                    .collect()
            });
            let prev_tab = active_tab.get_untracked();
            if prev_tab != next_tab {
                let dir = tab_direction(&prev_tab, &next_tab);
                let same_nonempty_items = !next_paths.is_empty()
                    && last_rendered_paths.with(|prev| *prev == next_paths);
                if same_nonempty_items {
                    let next_pulse = card_stagger_pulse.get_untracked().0.wrapping_add(1);
                    card_stagger_pulse.set((next_pulse, dir));
                } else {
                    let next_epoch = grid_stage_key.get_untracked().0.wrapping_add(1);
                    grid_stage_key.set((next_epoch, next_tab, Some(dir)));
                    header_scrolled.set(false);
                }
                active_tab.set(next_tab);
            }
            last_rendered_paths.replace(next_paths);
        }
    });

    view()
        .flex_1()
        .min_h(px(0.0))
        .child(
            view()
                .test_id("library-header")
                .flex_row()
                .items_center()
                .gap(px(tokens::SPACE_3))
                .px(px(tokens::SPACE_6))
                .pt(px(tokens::SPACE_6))
                .pb(px(tokens::SPACE_4))
                .border_b(px(tokens::BORDER))
                .border_color(move || {
                    if header_scrolled.get() {
                        ui::glass_hairline()
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                })
                .transition_colors()
                .style_with(move |s| ui::apply_spring_ease(s, ui::spring_snappy()))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .relative()
                        .overflow_hidden()
                        // Invisible sizer reserves exact native font-metric height for heading + caption.
                        .child(
                            view()
                                .gap(px(tokens::SPACE_1))
                                .invisible()
                                .pointer_events(PointerEvents::None)
                                .accessibility_elements_hidden(true)
                                .child(om::heading(" "))
                                .child(om::caption(" ")),
                        )
                        .child(
                            view().absolute().inset_0().child(ui::depth_page_stage(
                                move || active_tab.get(),
                                tab_direction,
                                |tab| {
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .gap(px(tokens::SPACE_1))
                                        .child(om::heading(tab.page_name()))
                                        .child(om::caption(tab.subtitle()))
                                },
                            )),
                        ),
                )
                .child(ui::horizontal_reveal(busy_open, move || {
                    view().pr(px(tokens::SPACE_1)).self_center().child(
                        om::badge("正在导入…")
                            .test_id("library-busy-badge")
                            .primary()
                            .rounded(px(ui::RADIUS_FULL))
                            .px(px(tokens::SPACE_2))
                            .self_center(),
                    )
                }))
                .child(view().w(px(220.0)).flex_shrink_0().child(ui::search_input(
                    "search-video",
                    "clear-search",
                    "搜索视频…",
                    "搜索视频",
                    move || query_sig.get(),
                    move |text: &SharedString| {
                        query_sig.set(text.clone());
                    },
                )))
                .child(
                    view()
                        .flex_row()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(tokens::SPACE_2))
                        .child(dynamic({
                            let c_mode = ctrl_open.clone();
                            move || {
                                if c_mode.manage_mode.get() {
                                    let c_count = c_mode.clone();
                                    let c_sel_all_state = c_mode.clone();
                                    let c_sel_all_act = c_mode.clone();
                                    let c_enq = c_mode.clone();
                                    let c_enq_dis = c_mode.clone();
                                    let c_rm = c_mode.clone();
                                    let c_rm_dis = c_mode.clone();
                                    let c_done = c_mode.clone();

                                    let all_selected = computed(move || {
                                        let selectable =
                                            c_sel_all_state.selectable_paths_for(active_tab.get());
                                        let selected = c_sel_all_state.selected_paths.get();
                                        !selectable.is_empty()
                                            && selectable.iter().all(|p| selected.contains(p))
                                    });
                                    let has_selectable = computed({
                                        let c = c_mode.clone();
                                        move || {
                                            !c.selectable_paths_for(active_tab.get()).is_empty()
                                        }
                                    });

                                    view()
                                        .flex_row()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap(px(tokens::SPACE_2))
                                        .child(
                                            text(move || {
                                                format!(
                                                    "已选 {} 项",
                                                    c_count.selected_paths.get().len()
                                                )
                                            })
                                            .px(px(tokens::SPACE_1))
                                            .text_size(px(tokens::TEXT_SM))
                                            .font_family(tokens::font_mono)
                                            .tabular_nums()
                                            .text_color(tokens::secondary),
                                        )
                                        .child(dynamic(move || {
                                            let is_all = all_selected.get();
                                            let c_act = c_sel_all_act.clone();
                                            ui::action_button(
                                                if is_all { "取消全选" } else { "全选" },
                                                Some("manage-select-all-btn"),
                                                ui::ActionButtonVariant::Secondary,
                                                ui::ActionIconHover::Lift,
                                                om::icon(IconName::Check).size(14.0),
                                                move || !has_selectable.get(),
                                                move || c_act.toggle_select_all(),
                                            )
                                            .into_element()
                                        }))
                                        .child(ui::action_button(
                                            "加入队列",
                                            Some("manage-enqueue-btn"),
                                            ui::ActionButtonVariant::Secondary,
                                            ui::ActionIconHover::Spin,
                                            om::icon(IconName::Plus).size(14.0),
                                            move || c_enq_dis.selected_paths.get().is_empty(),
                                            move || c_enq.enqueue_selected(),
                                        ))
                                        .child(ui::action_button(
                                            "移除",
                                            Some("manage-remove-btn"),
                                            ui::ActionButtonVariant::Secondary,
                                            ui::ActionIconHover::Tilt,
                                            om::icon(IconName::Trash).size(14.0),
                                            move || c_rm_dis.selected_paths.get().is_empty(),
                                            move || c_rm.request_batch_remove(),
                                        ))
                                        .child(ui::action_button(
                                            "完成",
                                            Some("manage-done-btn"),
                                            ui::ActionButtonVariant::TintedPrimary,
                                            ui::ActionIconHover::Lift,
                                            om::icon(IconName::Check).size(14.0),
                                            || false,
                                            move || c_done.exit_manage_mode(),
                                        ))
                                        .into_element()
                                } else {
                                    let c_manage_dis = c_mode.clone();
                                    let c_manage_act = c_mode.clone();
                                    let c_folder = ctrl_folder.clone();
                                    let c_open = ctrl_open.clone();

                                    view()
                                        .flex_row()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap(px(tokens::SPACE_2))
                                        .child(ui::action_button(
                                            "管理",
                                            Some("manage-videos-btn"),
                                            ui::ActionButtonVariant::Secondary,
                                            ui::ActionIconHover::Tilt,
                                            om::icon(IconName::Pencil).size(14.0),
                                            move || {
                                                c_manage_dis.busy.get()
                                                    || !c_manage_dis
                                                        .has_filtered_items_for(active_tab.get())
                                            },
                                            move || c_manage_act.enter_manage_mode(),
                                        ))
                                        .child(ui::action_button(
                                            "添加文件夹",
                                            Some("add-folder-btn"),
                                            ui::ActionButtonVariant::Secondary,
                                            ui::ActionIconHover::Lift,
                                            media_svg(MediaGlyph::FolderPlus, 15.0),
                                            {
                                                let c = c_folder.clone();
                                                move || c.busy.get()
                                            },
                                            move || c_folder.pick_media(true),
                                        ))
                                        .child(ui::action_button(
                                            "打开视频",
                                            Some("open-video-btn"),
                                            ui::ActionButtonVariant::TintedPrimary,
                                            ui::ActionIconHover::Tilt,
                                            media_svg(MediaGlyph::Film, 15.0),
                                            {
                                                let c = c_open.clone();
                                                move || c.busy.get()
                                            },
                                            move || c_open.pick_media(false),
                                        ))
                                        .into_element()
                                }
                            }
                        })),
                ),
        )
        .child(ui::crossfade_page_stage(
            move || grid_stage_key.get(),
            move |(epoch, initial_slot_tab, slot_enter_dir)| {
                build_library_tab_content(
                    ctrl_content.clone(),
                    epoch,
                    initial_slot_tab,
                    slot_enter_dir,
                    grid_stage_key,
                    card_stagger_pulse,
                    active_tab,
                    header_scrolled,
                )
            },
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(tokens::SPACE_2))
                .px(px(tokens::SPACE_6))
                .pt(px(tokens::SPACE_3))
                .pb(px(tokens::SPACE_4))
                .child(om::caption("本地文件 · 无需上传"))
                .child(view().flex_1())
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(tokens::SPACE_4))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(tokens::SPACE_2))
                                .child(om::caption("打开视频"))
                                .child(ui::shortcut("mod-o")),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(tokens::SPACE_2))
                                .child(om::caption("添加文件夹"))
                                .child(ui::shortcut("mod-shift-o")),
                        ),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn build_library_tab_content(
    ctrl: VetraController,
    epoch: u64,
    initial_tab: LibraryTab,
    initial_enter_dir: Option<ui::DepthDirection>,
    grid_stage_key: Signal<LibraryGridStageKey>,
    card_stagger_pulse: Signal<(u64, ui::DepthDirection)>,
    active_tab: Signal<LibraryTab>,
    header_scrolled: Signal<bool>,
) -> impl IntoElement {
    let ctrl_q_scroll = ctrl.clone();
    let ctrl_items = ctrl.clone();
    let ctrl_grid = ctrl.clone();

    let slot_tab = signal(initial_tab);
    let pending_mount_stagger = stored(initial_enter_dir);
    effect(move || {
        let next = active_tab.get();
        // Follow tab switches that reuse this grid slot (identical video list),
        // while staying frozen once a newer epoch takes over so this outgoing slot
        // slides out with its original section heading and cards intact.
        if grid_stage_key.get_untracked().0 == epoch && slot_tab.get_untracked() != next {
            slot_tab.set(next);
        }
    });

    // Deduplicate identical Media slices so switching between tabs with the same
    // video list never tears down or remounts unchanged media cards and covers.
    let visible_items = computed(move || {
        let tab = slot_tab.get();
        ctrl_items.filtered_items_for(tab)
    });

    let scroll_ref = element_ref();
    let tab_scrolled = signal(false);
    let show_top = signal(false);

    // Only scroll the library to top when the active sidebar re-click targets a Library tab
    // and this slot is the live epoch (so re-clicking Settings preserves the hidden library's offset).
    let seen_scroll_tick = stored(untracked(|| ctrl.scroll_top_tick.get()));
    let ctrl_scroll_tick = ctrl.clone();
    effect(move || {
        let current = ctrl_scroll_tick.scroll_top_tick.get();
        if seen_scroll_tick.replace(current) != current
            && grid_stage_key.get_untracked().0 == epoch
            && ctrl_scroll_tick
                .route
                .get_untracked()
                .library_tab()
                .is_some()
        {
            ui::scroll_to_top(scroll_ref);
        }
    });

    effect(move || {
        let is_scrolled = tab_scrolled.get();
        if grid_stage_key.get_untracked().0 == epoch
            && header_scrolled.get_untracked() != is_scrolled
        {
            header_scrolled.set(is_scrolled);
        }
    });

    let last_query = stored(untracked(|| ctrl_q_scroll.query.get()));
    let items_initialized = stored(false);
    effect(move || {
        let next = ctrl_q_scroll.query.get();
        if last_query.with(|prev| *prev != next) {
            last_query.replace(next);
            pending_mount_stagger.replace(None);
            if grid_stage_key.get_untracked().0 == epoch {
                ui::scroll_to_top(scroll_ref);
            }
        }
    });
    let ctrl_items_stagger = ctrl.clone();
    effect(move || {
        ctrl_items_stagger.items.with(|_| {});
        if items_initialized.replace(true) {
            pending_mount_stagger.replace(None);
        }
    });

    let section_direction = |prev: &LibraryTab, next: &LibraryTab| {
        if next.order() >= prev.order() {
            ui::DepthDirection::Forward
        } else {
            ui::DepthDirection::Backward
        }
    };

    let section_header = view()
        .pt(px(tokens::SPACE_3))
        .pb(px(tokens::SPACE_4))
        .child(
            view()
                .relative()
                .overflow_hidden()
                // Invisible sizer reserves exact native height of section title + count badge.
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(tokens::SPACE_2))
                        .invisible()
                        .pointer_events(PointerEvents::None)
                        .accessibility_elements_hidden(true)
                        .child(om::title(" "))
                        .child(
                            om::badge("0")
                                .outline(true)
                                .rounded(px(ui::RADIUS_FULL))
                                .px(px(tokens::SPACE_2))
                                .self_center(),
                        ),
                )
                .child(
                    view().absolute().inset_0().child(ui::depth_page_stage(
                        move || slot_tab.get(),
                        section_direction,
                        move |tab| {
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(tokens::SPACE_2))
                                .child(om::title(tab.section_title()))
                                .child(
                                    om::badge(move || {
                                        SharedString::from(format!(
                                            "{}",
                                            visible_items.with(Vec::len)
                                        ))
                                    })
                                    .outline(true)
                                    .rounded(px(ui::RADIUS_FULL))
                                    .px(px(tokens::SPACE_2))
                                    .font_family(tokens::font_mono)
                                    .tabular_nums()
                                    .self_center(),
                                )
                        },
                    )),
                ),
        );

    let cols = signal(4usize);
    let stagger_played_mask = stored(0u8);
    let ctrl_row = ctrl_grid.clone();
    let ctrl_empty = ctrl_grid.clone();
    let row_count = computed(move || {
        let n = visible_items.with(Vec::len);
        let c = cols.get().max(1);
        n.div_ceil(c)
    });

    let list = virtual_list(move || row_count.get(), move |at| {
        build_virtual_media_row(
            ctrl_row.clone(),
            visible_items,
            cols,
            at,
            epoch,
            grid_stage_key,
            card_stagger_pulse,
            pending_mount_stagger,
            stagger_played_mask,
        )
    })
    .test_id("library-scroll")
    .element_ref(&scroll_ref)
    .smooth_wheel(true)
    .estimated_item_size(px(214.0))
    .row_gap(px(tokens::SPACE_4))
    .content_padding_x(px(tokens::SPACE_6))
    .content_padding_bottom(px(tokens::SPACE_4))
    .header(section_header)
    .empty(dynamic(move || {
        let empty_tab = slot_tab.get();
        build_empty_library(ctrl_empty.clone(), empty_tab).into_element()
    }))
    .flex_1()
    .min_h(px(0.0))
    .event_throttle(32.0)
    .on_layout(move |bounds: &Bounds<Points>| {
        if bounds.size.width.0 <= 1.0 {
            return;
        }
        let inner = (bounds.size.width.0 - tokens::SPACE_6 * 2.0).max(232.0);
        let next_cols = ((inner + tokens::SPACE_4) / (232.0 + tokens::SPACE_4))
            .floor()
            .max(1.0) as usize;
        if cols.get_untracked() != next_cols {
            cols.set(next_cols);
        }
    })
    .on_scroll(move |e: &ScrollEvent| {
        ui::track_scroll_offset(e.offset.y.0, show_top, Some(tab_scrolled));
    });

    ui::scroll_overlay_with_back_to_top(scroll_ref, show_top, list)
}

fn build_empty_library(ctrl: VetraController, tab: LibraryTab) -> impl IntoElement {
    let has_query = !ctrl.query.get().is_empty();
    let title = if has_query {
        "没有找到匹配的视频"
    } else {
        match tab {
            LibraryTab::Favorites => "收藏你想重温的片刻",
            LibraryTab::Recent => "播放后，这里会留下足迹",
            LibraryTab::All => "这里，还缺一部好片。",
        }
    };
    let description = if has_query {
        "换个关键词试试，或清除当前搜索条件。"
    } else {
        match tab {
            LibraryTab::Favorites => "在视频卡片上点击爱心，即可收藏到这里。",
            LibraryTab::Recent => "开始观看任意视频后，会自动记录进度并显示在这里。",
            LibraryTab::All => "从右上角打开视频、添加文件夹，或直接拖入本地文件。",
        }
    };

    let emblem = if has_query {
        om::icon(IconName::Search).size(20.0).into_element()
    } else {
        match tab {
            LibraryTab::Favorites => om::icon(IconName::Heart).size(20.0).into_element(),
            LibraryTab::Recent => media_svg(MediaGlyph::History, 20.0).into_element(),
            LibraryTab::All => media_svg(MediaGlyph::Film, 20.0).into_element(),
        }
    };

    let mut container = view()
        .flex_1()
        .min_h(px(320.0))
        .items_center()
        .justify_center()
        .gap(px(tokens::SPACE_3))
        .py(px(tokens::SPACE_6))
        .child(
            view()
                .size(px(48.0))
                .rounded(px(ui::RADIUS_FULL))
                .items_center()
                .justify_center()
                .bg(ui::glass_subtle_bg())
                .border(px(tokens::BORDER))
                .border_color(ui::glass_hairline())
                .text_color(tokens::secondary)
                .child(emblem),
        )
        .child(
            view()
                .items_center()
                .gap(px(tokens::SPACE_1))
                .child(
                    text(title)
                        .text_size(px(tokens::TEXT_LG))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens::bright),
                )
                .child(om::caption(description)),
        );

    if has_query {
        let query_sig = ctrl.query;
        container = container.child(
            view().pt(px(tokens::SPACE_1)).child(ui::action_button(
                "清除搜索",
                Some("empty-clear-search"),
                ui::ActionButtonVariant::Secondary,
                ui::ActionIconHover::Spin,
                om::icon(IconName::X).size(14.0),
                || false,
                move || query_sig.set(SharedString::from("")),
            )),
        );
    }

    container
}

fn build_media_card(
    ctrl: VetraController,
    item: Media,
    motion_ctx: CardMotionCtx,
) -> impl IntoElement {
    let key = thumbnail_key(&item);
    let path_play = item.path.clone();
    let path_fav = item.path.clone();
    let path_queue = item.path.clone();
    let path_del = item.path.clone();
    let path_sel_card = item.path.clone();
    let path_playing_sig = item.path.clone();
    let path_selected_sig = item.path.clone();
    let is_fav = item.favorite;
    let duration = item.duration;
    let title_str = item.title.clone();
    let title_for_label = item.title.clone();

    let ext = Path::new(&item.path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("VIDEO")
        .to_uppercase();
    let meta_text = if item.position > 0.0 {
        format!("继续播放 · {}", clock(item.position))
    } else {
        format!("{ext} · {:.1} MB", item.size as f64 / 1_000_000.0)
    };

    let can_stagger = motion_ctx.index < ui::MAX_STAGGER_CARDS;
    let card_motion = can_stagger.then(motion);
    if let Some(m) = card_motion {
        if let Some(dir) = motion_ctx.mount_dir {
            ui::play_card_stagger(m, motion_ctx.index, motion_ctx.total, dir);
        }
        let last_pulse = stored(untracked(|| motion_ctx.stagger_pulse.get().0));
        effect(move || {
            let (pulse, dir) = motion_ctx.stagger_pulse.get();
            if last_pulse.replace(pulse) != pulse
                && motion_ctx.grid_stage_key.get_untracked().0 == motion_ctx.epoch
            {
                ui::play_card_stagger(m, motion_ctx.index, motion_ctx.total, dir);
            }
        });
        cleanup(move || {
            m.stop();
        });
    }

    let c_thumb = ctrl.clone();
    let c_thumb_req = ctrl.clone();
    let item_for_thumb = item.clone();
    let c_play = ctrl.clone();
    let c_sel_body = ctrl.clone();
    let c_fav = ctrl.clone();
    let c_queue = ctrl.clone();
    let c_del = ctrl.clone();
    let c_playing = ctrl.clone();
    let c_selected = ctrl.clone();
    let manage_mode = ctrl.manage_mode;

    let thumb_memo = computed(move || c_thumb.thumbs.with(|m| m.get(&key).cloned()));
    effect(move || {
        let route = c_thumb_req.route.get();
        if route.library_tab().is_some() && thumb_memo.get().is_none() {
            c_thumb_req.ensure_thumbnail(&item_for_thumb);
        }
    });

    let is_playing = computed(move || {
        c_playing
            .current
            .get()
            .as_ref()
            .map(|c| c.path.as_str())
            == Some(path_playing_sig.as_str())
    });
    let is_selected = computed(move || c_selected.selected_paths.get().contains(&path_selected_sig));

    let card_body = view()
        .w(px(232.0))
        .rounded(px(ui::RADIUS_XL))
        .bg(ui::glass_card_bg())
        .bg_linear(deg(158.0))
        .gradient_from(ui::glass_sheen_from())
        .gradient_via(ui::glass_sheen_via())
        .gradient_to(ui::glass_sheen_to())
        .border(px(tokens::BORDER))
        .border_color(move || {
            if manage_mode.get() && is_selected.get() {
                ui::glass_accent_bright()
            } else {
                ui::glass_border()
            }
        })
        .shadow(ui::glass_card_shadow())
        .transition()
        .style_with(move |s| ui::apply_spring_ease(s, ui::spring_snappy()))
        .hover(|s| {
            s.border_color(ui::glass_focus_border())
                .shadow(ui::card_hover_shadow())
                .translate_y(px(-2.0))
        })
        .child(
            view()
                .w_full()
                .h(px(130.0))
                .rounded_t(px(ui::RADIUS_XL - tokens::BORDER))
                .bg(ui::glass_inset_bg())
                .items_center()
                .justify_center()
                .overflow_hidden()
                .cursor_pointer()
                .accessible(true)
                .role(AccessibilityRole::Button)
                .disabled(move || manage_mode.get() && is_playing.get())
                .accessibility_state(move || AccessibilityState {
                    selected: manage_mode.get() && is_selected.get(),
                    ..AccessibilityState::default()
                })
                .label(move || {
                    if manage_mode.get() {
                        if is_selected.get() {
                            SharedString::from(format!("取消选择 {title_for_label}"))
                        } else {
                            SharedString::from(format!("选择 {title_for_label}"))
                        }
                    } else {
                        SharedString::from(format!("播放 {title_for_label}"))
                    }
                })
                .active(|s| s.opacity(0.85))
                .on_press(move |_: &PressEvent| {
                    if manage_mode.get_untracked() {
                        c_play.toggle_select(&path_play);
                    } else {
                        c_play.play_from_filtered(&path_play);
                    }
                })
                .child(dynamic(move || {
                    if let Some(uri) = thumb_memo.get() {
                        image(uri)
                            .w_full()
                            .h_full()
                            .object_fit(ResizeMode::Cover)
                            .into_element()
                    } else {
                        view()
                            .items_center()
                            .justify_center()
                            .text_color(tokens::secondary)
                            .child(media_svg(MediaGlyph::Film, 28.0))
                            .into_element()
                    }
                }))
                .child(when(
                    move || manage_mode.get(),
                    move || {
                        view()
                            .absolute()
                            .left(px(8.0))
                            .top(px(8.0))
                            .size(px(22.0))
                            .rounded(px(ui::RADIUS_FULL))
                            .items_center()
                            .justify_center()
                            .border(px(tokens::BORDER))
                            .border_color(move || {
                                if is_selected.get() {
                                    ui::glass_accent_bright()
                                } else {
                                    AdaptiveColor::from(rgba(0xffff_ff66))
                                }
                            })
                            .bg(move || {
                                if is_selected.get() {
                                    ui::glass_accent()
                                } else {
                                    AdaptiveColor::from(rgba(0x0506_0888))
                                }
                            })
                            .opacity(move || if is_playing.get() { 0.35_f32 } else { 1.0_f32 })
                            .pointer_events(PointerEvents::None)
                            .child(when(
                                move || is_selected.get(),
                                move || om::icon(IconName::Check).size(12.0).text_color(white()),
                            ))
                    },
                ))
                .child(when(
                    move || duration > 0.0,
                    move || {
                        view()
                            .absolute()
                            .right(px(8.0))
                            .bottom(px(8.0))
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(ui::RADIUS_FULL))
                            .bg(rgba(0x0506_08cc))
                            .border(px(tokens::BORDER))
                            .border_color(rgba(0xffff_ff26))
                            .child(
                                text(clock(duration))
                                    .text_size(px(tokens::TEXT_XS))
                                    .font_family(tokens::font_mono)
                                    .tabular_nums()
                                    .text_shadow(ui::text_halo())
                                    .text_color(white()),
                            )
                    },
                )),
        )
        .child(
            view()
                .p(px(tokens::SPACE_3))
                .gap(px(tokens::SPACE_1))
                .on_press(move |_: &PressEvent| {
                    if manage_mode.get_untracked() {
                        c_sel_body.toggle_select(&path_sel_card);
                    }
                })
                .child(
                    text(title_str.clone())
                        .text_size(px(tokens::TEXT_MD))
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .text_color(tokens::bright),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(tokens::SPACE_1))
                        .child(
                            text(meta_text)
                                .flex_1()
                                .truncate()
                                .text_size(px(tokens::TEXT_XS))
                                .tabular_nums()
                                .text_color(tokens::secondary),
                        )
                        .child(card_icon_button(
                            IconName::Heart,
                            format!("收藏 {}", item.title),
                            is_fav,
                            move || manage_mode.get(),
                            move || c_fav.toggle_favorite(&path_fav),
                        ))
                        .child(card_icon_button(
                            IconName::Plus,
                            format!("加入队列 {}", item.title),
                            true,
                            move || manage_mode.get(),
                            move || c_queue.enqueue(&path_queue),
                        ))
                        .child(card_icon_button(
                            IconName::Trash,
                            format!("删除 {}", item.title),
                            true,
                            move || is_playing.get() || manage_mode.get(),
                            move || c_del.remove_from_library(&path_del),
                        )),
                ),
        );

    if let Some(m) = card_motion {
        view().bind_motion(&m).child(card_body)
    } else {
        card_body
    }
}

#[allow(clippy::too_many_arguments)]
fn build_virtual_media_row(
    ctrl: VetraController,
    visible_items: Memo<Vec<Media>>,
    cols: Signal<usize>,
    at: Position,
    epoch: u64,
    grid_stage_key: Signal<LibraryGridStageKey>,
    stagger_pulse: Signal<(u64, ui::DepthDirection)>,
    pending_mount_stagger: Stored<Option<ui::DepthDirection>>,
    stagger_played_mask: Stored<u8>,
) -> impl IntoElement {
    dynamic(move || {
        let row_idx = at.index();
        let c_count = cols.get().max(1);
        let start = row_idx * c_count;
        let (total, row_items): (usize, Vec<Media>) = visible_items.with(|v| {
            let total = v.len();
            if start >= total {
                (total, Vec::new())
            } else {
                let end = (start + c_count).min(total);
                (total, v[start..end].to_vec())
            }
        });
        let mount_dir = pending_mount_stagger.with(|d| *d);
        let c = ctrl.clone();
        view()
            .flex_row()
            .gap(px(tokens::SPACE_4))
            .p(px(2.0))
            .children(row_items.into_iter().enumerate().map(move |(offset, item)| {
                let index = start + offset;
                let card_mount_dir = if index < ui::MAX_STAGGER_CARDS {
                    mount_dir.and_then(|dir| {
                        let bit = 1u8 << index;
                        let mask = stagger_played_mask.get();
                        if (mask & bit) != 0 {
                            None
                        } else {
                            stagger_played_mask.replace(mask | bit);
                            Some(dir)
                        }
                    })
                } else {
                    None
                };
                build_media_card(
                    c.clone(),
                    item,
                    CardMotionCtx {
                        epoch,
                        grid_stage_key,
                        stagger_pulse,
                        mount_dir: card_mount_dir,
                        index,
                        total,
                    },
                )
            }))
    })
}

fn card_icon_button(
    icon: IconName,
    label: impl Into<SharedString>,
    prominent: bool,
    disabled: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> View {
    let label = label.into();
    let fg = if prominent {
        ui::control_fg()
    } else {
        tokens::secondary()
    };
    view()
        .size(px(tokens::CONTROL_SM))
        .items_center()
        .justify_center()
        .rounded(px(ui::RADIUS_FULL))
        .border(px(tokens::BORDER))
        .border_color(AdaptiveColor::TRANSPARENT)
        .bg(AdaptiveColor::TRANSPARENT)
        .text_color(fg)
        .cursor_pointer()
        .transition()
        .style_with(move |s| ui::apply_spring_ease(s, ui::spring_snappy()))
        .hover(|s| {
            s.bg(ui::control_hover_bg())
                .border_color(ui::control_hover_border())
                .text_color(ui::control_fg())
                .scale(1.06)
        })
        .active(|s| s.bg(ui::control_pressed_bg()).scale(0.92))
        .focus_visible(|s| s.border_color(tokens::focus_border))
        .disabled_style(|s| s.opacity(0.32))
        .disabled(disabled)
        .accessible(true)
        .role(AccessibilityRole::Button)
        .label(label)
        .on_press(move |_: &PressEvent| on_press())
        .child(om::icon(icon).size(14.0).text_color(fg))
}

// ---- Now Playing View -----------------------------------------------------

fn build_player_view(ctrl: VetraController, chrome: PlayerChrome) -> impl IntoElement {
    let c_hdr_fs = ctrl.clone();
    let c_hdr = ctrl.clone();
    let c_stage = ctrl.clone();
    let c_loaded = ctrl.clone();
    let c_placeholder = ctrl.clone();
    let c_queue_vis = ctrl.clone();
    let c_queue = ctrl.clone();
    let c_tracks_vis = ctrl.clone();
    let c_tracks = ctrl.clone();
    let c_bar = ctrl;

    let queue_open = computed(move || {
        c_queue_vis.queue_visible.get()
            && !c_queue_vis.fullscreen.get()
            && window().width.0 >= 1050.0
    });

    view()
        .flex_1()
        .flex_row()
        .min_h(px(0.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .relative()
                .overflow_hidden()
                .child(
                    view()
                        .test_id("player-video-stage")
                        .flex_1()
                        .w_full()
                        .h_full()
                        .bg(rgb(0x050608))
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .on_press(move |ev: &PressEvent| {
                            if ev.clicks >= 2 {
                                c_stage.toggle_fullscreen();
                            }
                        })
                        .child(
                            nsh_core::prelude::native("vetra.video")
                                .w_full()
                                .h_full()
                                .prop("active", move || json!(c_loaded.current.get().is_some())),
                        )
                        .child(when(
                            {
                                let c = c_loaded.clone();
                                move || !c.player_state.get().loaded
                            },
                            move || {
                                let c_cap = c_placeholder.clone();
                                view()
                                    .absolute()
                                    .inset_0()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(tokens::SPACE_3))
                                    .pointer_events(PointerEvents::None)
                                    .child(
                                        view()
                                            .text_color(ui::control_fg())
                                            .child(media_svg(MediaGlyph::Play, 44.0)),
                                    )
                                    .child(
                                        om::caption(move || {
                                            if c_cap.current.get().is_some() || c_cap.busy.get() {
                                                SharedString::from("正在准备画面…")
                                            } else {
                                                SharedString::from("未找到可播放的视频")
                                            }
                                        })
                                        .text_shadow(ui::text_halo()),
                                    )
                            },
                        )),
                )
                .child(when(
                    move || !c_hdr_fs.fullscreen.get(),
                    move || build_player_header(c_hdr.clone(), chrome),
                ))
                .child(
                    view()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .child(
                            nsh_base::collapsible()
                                .open(move || c_tracks_vis.tracks_visible.get())
                                .reveal(true)
                                .reveal_spring(Some(ui::spring_reveal()))
                                .content(build_tracks_bar(c_tracks.clone())),
                        )
                        .child(build_transport_bar(c_bar)),
                ),
        )
        .child(ui::horizontal_reveal(queue_open, move || {
            build_queue_panel(c_queue.clone(), queue_open)
        }))
}

fn build_player_header(ctrl: VetraController, chrome: PlayerChrome) -> impl IntoElement {
    let c_back = ctrl.clone();
    let c_title = ctrl.clone();
    let c_open = ctrl.clone();
    let c_win = ctrl.clone();
    let queue_visible = ctrl.queue_visible;

    let leading_button = match chrome {
        PlayerChrome::Hub => om::icon_button(IconName::ArrowLeft, "返回媒体库")
            .rounded(px(ui::RADIUS_FULL))
            .text_color(ui::control_fg())
            .self_center()
            .on_press(move || c_back.back_to_library())
            .into_element(),
        PlayerChrome::Focused => om::icon_button(IconName::Folder, "打开媒体库")
            .test_id("focused-open-library")
            .rounded(px(ui::RADIUS_FULL))
            .text_color(ui::control_fg())
            .self_center()
            .on_press(move || c_back.enter_hub())
            .into_element(),
    };

    let mut header = view()
        .test_id("player-header")
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(48.0))
        .px(px(tokens::SPACE_4))
        .flex_row()
        .items_center()
        .gap(px(tokens::SPACE_3))
        .bg_linear(deg(180.0))
        .gradient_from(ui::player_scrim_strong())
        .gradient_via(ui::player_scrim_mid())
        .gradient_to(ui::player_scrim_clear())
        .child(leading_button)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .child(
                    text(move || {
                        if let Some(curr) = c_title.current.get() {
                            return SharedString::from(curr.title);
                        }
                        SharedString::from("选择一个视频开始播放")
                    })
                    .text_size(px(tokens::TEXT_MD))
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .text_shadow(ui::text_halo())
                    .text_color(tokens::bright),
                ),
        )
        .child(
            om::icon_button(IconName::Folder, "打开其他视频")
                .rounded(px(ui::RADIUS_FULL))
                .text_color(ui::control_fg())
                .self_center()
                .on_press(move || c_open.pick_media(false)),
        )
        .child(panel_toggle_button(
            MediaGlyph::Queue,
            "播放队列",
            queue_visible,
        ));

    if chrome == PlayerChrome::Focused {
        header = header
            .window_drag(true)
            .child(build_window_controls(c_win));
    }

    header
}

fn build_queue_panel(ctrl: VetraController, open: Memo<bool>) -> impl IntoElement {
    let c_count = ctrl.clone();
    let c_list = ctrl.clone();
    let c_lib = ctrl;

    let m_header = motion();
    let m_list = motion();
    let m_footer = motion();
    ui::bind_stagger_reveal(move || open.get(), [m_header, m_list, m_footer]);

    let last_revealed = stored(None::<String>);
    effect(move || {
        if !open.get() {
            last_revealed.replace(None);
        }
    });

    view()
        .w(px(264.0))
        .flex_1()
        .min_h(px(0.0))
        .flex_shrink_0()
        .bg(ui::glass_island_bg())
        .bg_linear(deg(160.0))
        .gradient_from(ui::glass_sheen_via())
        .gradient_to(ui::glass_sheen_to())
        .border_l(px(tokens::BORDER))
        .border_color(ui::glass_hairline())
        .child(
            view()
                .flex_row()
                .items_center()
                .px(px(tokens::SPACE_4))
                .py(px(tokens::SPACE_3))
                .border_b(px(tokens::BORDER))
                .border_color(ui::glass_hairline())
                .bind_motion(&m_header)
                .child(om::title("播放队列").flex_1())
                .child(
                    om::badge(move || {
                        SharedString::from(format!("{}", c_count.queue.get().len()))
                    })
                    .outline(true)
                    .rounded(px(ui::RADIUS_FULL))
                    .px(px(tokens::SPACE_2))
                    .font_family(tokens::font_mono)
                    .tabular_nums()
                    .self_center(),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .bind_motion(&m_list)
                .child(
                    ui::smooth_scroll()
                        .flex_1()
                        .test_id("queue-scroll")
                        .child(dynamic(move || {
                            let queue = c_list.queue.get();
                            let current = c_list.current.get();
                            let c = c_list.clone();

                            view()
                                .p(px(tokens::SPACE_2))
                                .gap(px(tokens::SPACE_1))
                                .children(queue.into_iter().enumerate().map(|(idx, item)| {
                                    let is_curr = current
                                        .as_ref()
                                        .is_some_and(|curr| curr.path == item.path);
                                    let title = item.title.clone();
                                    let play_item = item.clone();
                                    let curr_key = item.path.clone();
                                    let rm_path = item.path;
                                    let c_play = c.clone();
                                    let c_rm = c.clone();

                                    let mut row = view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(tokens::SPACE_1));

                                    if is_curr {
                                        let row_ref = element_ref();
                                        let curr_path = Some(curr_key);
                                        let try_reveal = move || {
                                            if open.get_untracked()
                                                && untracked(|| {
                                                    last_revealed.with(|prev| *prev != curr_path)
                                                })
                                            {
                                                last_revealed.replace(curr_path.clone());
                                                row_ref.reveal(
                                                    RevealOptions::default()
                                                        .vertical(ScrollAlignment::Center)
                                                        .animated(!reduce_motion()),
                                                );
                                            }
                                        };
                                        let was_open = stored(untracked(|| open.get()));
                                        let retry_reveal = try_reveal.clone();
                                        effect(move || {
                                            let is_open = open.get();
                                            if was_open.replace(is_open) != is_open && is_open {
                                                retry_reveal();
                                            }
                                        });
                                        row = row.element_ref(&row_ref).on_layout(
                                            move |_: &Bounds<Points>| {
                                                try_reveal();
                                            },
                                        );
                                    }

                                    row.child(
                                        view()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .flex_row()
                                            .items_center()
                                            .gap(px(tokens::SPACE_2))
                                            .px(px(tokens::SPACE_2))
                                            .py(px(6.0))
                                            .rounded(px(ui::RADIUS_MD))
                                            .bg(move || {
                                                if is_curr {
                                                    tokens::selected_fill()
                                                } else {
                                                    transparent_black().into()
                                                }
                                            })
                                            .transition_colors()
                                            .style_with(|s| {
                                                ui::apply_spring_ease(s, ui::spring_snappy())
                                            })
                                            .hover(|s| s.bg(tokens::hover_fill))
                                            .accessible(true)
                                            .role(AccessibilityRole::Button)
                                            .label(format!("播放队列项 {title}"))
                                            .on_press(move |_: &PressEvent| {
                                                c_play.play_item(play_item.clone())
                                            })
                                            .child(
                                                text(format!("{:02}", idx + 1))
                                                    .text_size(px(tokens::TEXT_XS))
                                                    .font_family(tokens::font_mono)
                                                    .tabular_nums()
                                                    .text_color(tokens::secondary),
                                            )
                                            .child(
                                                text(title)
                                                    .flex_1()
                                                    .truncate()
                                                    .text_size(px(tokens::TEXT_MD))
                                                    .text_color(move || {
                                                        if is_curr {
                                                            tokens::accent()
                                                        } else {
                                                            tokens::foreground()
                                                        }
                                                    }),
                                            ),
                                    )
                                    .child(
                                        om::icon_button(
                                            IconName::X,
                                            format!("移出队列 {}", idx + 1),
                                        )
                                        .small()
                                        .rounded(px(ui::RADIUS_SM))
                                        .text_color(ui::control_fg())
                                        .self_center()
                                        .disabled(is_curr)
                                        .on_press(move || c_rm.remove_from_queue(&rm_path)),
                                    )
                                }))
                        })),
                ),
        )
        .child(
            view()
                .p(px(tokens::SPACE_3))
                .border_t(px(tokens::BORDER))
                .border_color(ui::glass_hairline())
                .bind_motion(&m_footer)
                .child(
                    om::button("浏览媒体库")
                        .w_full()
                        .rounded(px(ui::RADIUS_FULL))
                        .text_color(ui::control_fg())
                        .on_press(move || c_lib.enter_hub()),
                ),
        )
}

fn build_tracks_bar(ctrl: VetraController) -> impl IntoElement {
    let c_vis = ctrl.clone();
    let c_audio = ctrl.clone();
    let c_audio_set = ctrl.clone();
    let c_sub = ctrl.clone();
    let c_sub_set = ctrl.clone();
    let c_add_sub = ctrl.clone();
    let c_close = ctrl;

    let m_audio = motion();
    let m_sub = motion();
    let m_add = motion();
    let m_close = motion();
    ui::bind_stagger_reveal(
        move || c_vis.tracks_visible.get(),
        [m_audio, m_sub, m_add, m_close],
    );

    let build_items = |tracks: &[mpv::Track], kind: &str| -> (Vec<SelectItem>, SharedString) {
        let mut items = vec![SelectItem::new("no", "关闭")];
        let mut selected = SharedString::from("no");
        for tr in tracks.iter().filter(|t| t.kind == kind) {
            let mut parts = vec![tr.id.to_string()];
            if !tr.language.is_empty() {
                parts.push(tr.language.clone());
            }
            if !tr.title.is_empty() {
                parts.push(tr.title.clone());
            }
            let val = tr.id.to_string();
            items.push(SelectItem::new(val.clone(), parts.join(" · ")));
            if tr.selected {
                selected = val.into();
            }
        }
        (items, selected)
    };

    view()
        .flex_row()
        .items_center()
        .px(px(tokens::SPACE_6))
        .py(px(tokens::SPACE_2))
        .gap(px(tokens::SPACE_3))
        .bg(ui::glass_dock_bg())
        .border_t(px(tokens::BORDER))
        .border_color(ui::glass_hairline())
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(tokens::SPACE_3))
                .bind_motion(&m_audio)
                .child(om::caption("音轨"))
                .child(
                    view().w(px(190.0)).child(ui::select(
                        move || build_items(&c_audio.player_state.get().tracks, "audio").0,
                        {
                            let c = c_audio.clone();
                            move || Some(build_items(&c.player_state.get().tracks, "audio").1)
                        },
                        "关闭",
                        "音轨",
                        move |val: &SharedString| {
                            c_audio_set.set_track("aid", val.as_ref());
                        },
                    )),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(tokens::SPACE_3))
                .bind_motion(&m_sub)
                .child(om::caption("字幕"))
                .child(
                    view().w(px(190.0)).child(ui::select(
                        move || build_items(&c_sub.player_state.get().tracks, "sub").0,
                        {
                            let c = c_sub.clone();
                            move || Some(build_items(&c.player_state.get().tracks, "sub").1)
                        },
                        "关闭",
                        "字幕",
                        move |val: &SharedString| {
                            c_sub_set.set_track("sid", val.as_ref());
                        },
                    )),
                ),
        )
        .child(view().flex_1())
        .child(
            view()
                .self_center()
                .bind_motion(&m_add)
                .child(
                    nsh_base::button()
                        .group()
                        .flex_row()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .h(px(tokens::CONTROL_SM + 2.0))
                        .px(px(tokens::SPACE_3 - 2.0))
                        .gap(px(tokens::SPACE_1))
                        .rounded(px(ui::RADIUS_FULL))
                        .border(px(tokens::BORDER))
                        .border_color(ui::glass_border())
                        .bg(ui::glass_subtle_bg())
                        .text_color(ui::control_fg())
                        .text_size(px(tokens::TEXT_SM))
                        .cursor_pointer()
                        .accessibility_label("添加外挂字幕")
                        .transition()
                        .style_with(move |s| ui::apply_spring_ease(s, ui::spring_snappy()))
                        .hover(|s| {
                            s.bg(tokens::hover_fill)
                                .border_color(tokens::focus_border)
                                .scale(1.04)
                        })
                        .focus_visible(|s| {
                            s.bg(tokens::hover_fill)
                                .border_color(tokens::focus_border)
                        })
                        .active(|s| s.bg(tokens::pressed_fill).scale(0.94))
                        .on_press(move || c_add_sub.pick_subtitle())
                        .child(
                            om::icon(IconName::Plus)
                                .size(14.0)
                                .transition_transform()
                                .style_with(move |s| ui::apply_spring_ease(s, ui::spring_bouncy()))
                                .group_hover(|s| s.rotate(deg(90.0))),
                        )
                        .child(text("添加外挂字幕").text_color(ui::control_fg())),
                ),
        )
        .child(
            view()
                .self_center()
                .bind_motion(&m_close)
                .child(
                    nsh_base::button()
                        .group()
                        .flex_row()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .size(px(tokens::CONTROL_SM + 2.0))
                        .rounded(px(ui::RADIUS_FULL))
                        .border(px(tokens::BORDER))
                        .border_color(AdaptiveColor::TRANSPARENT)
                        .bg(AdaptiveColor::TRANSPARENT)
                        .text_color(ui::control_fg())
                        .cursor_pointer()
                        .accessibility_label("关闭音轨面板")
                        .transition()
                        .style_with(move |s| ui::apply_spring_ease(s, ui::spring_snappy()))
                        .hover(|s| s.bg(tokens::hover_fill).scale(1.08))
                        .focus_visible(|s| {
                            s.bg(tokens::hover_fill)
                                .border_color(tokens::focus_border)
                        })
                        .active(|s| s.bg(tokens::pressed_fill).scale(0.90))
                        .on_press(move || c_close.tracks_visible.set(false))
                        .child(
                            om::icon(IconName::X)
                                .size(14.0)
                                .transition_transform()
                                .style_with(move |s| ui::apply_spring_ease(s, ui::spring_bouncy()))
                                .group_hover(|s| s.rotate(deg(90.0))),
                        ),
                ),
        )
}

fn build_transport_bar(ctrl: VetraController) -> impl IntoElement {
    let c_pos_txt = ctrl.clone();
    let c_dur_txt = ctrl.clone();
    let c_seek_val = ctrl.clone();
    let c_seek_max = ctrl.clone();
    let c_seek_dis = ctrl.clone();
    let c_seek_chg = ctrl.clone();
    let c_seek_end = ctrl.clone();
    let c_layout = ctrl.clone();
    let c_hover = ctrl.clone();
    let c_leave = ctrl.clone();

    let c_prev = ctrl.clone();
    let c_rew = ctrl.clone();
    let c_play_icon = ctrl.clone();
    let c_play_lbl = ctrl.clone();
    let c_play_dis = ctrl.clone();
    let c_play_act = ctrl.clone();
    let c_fwd = ctrl.clone();
    let c_next = ctrl.clone();

    let c_mute_icon = ctrl.clone();
    let c_mute_act = ctrl.clone();
    let c_vol_val = ctrl.clone();
    let c_vol_chg = ctrl.clone();
    let c_vol_txt = ctrl.clone();

    let c_spd_val = ctrl.clone();
    let c_spd_chg = ctrl.clone();
    let tracks_visible = ctrl.tracks_visible;
    let c_shot_dis = ctrl.clone();
    let c_shot = ctrl.clone();
    let c_rep_on = ctrl.clone();
    let c_rep = ctrl.clone();
    let c_fs_icon = ctrl.clone();
    let c_fs = ctrl;

    let speed_items = vec![
        SelectItem::new("0.5", "0.5×"),
        SelectItem::new("0.75", "0.75×"),
        SelectItem::new("1", "1×"),
        SelectItem::new("1.25", "1.25×"),
        SelectItem::new("1.5", "1.5×"),
        SelectItem::new("1.75", "1.75×"),
        SelectItem::new("2", "2×"),
    ];

    view()
        .test_id("player-transport-bar")
        .px(px(tokens::SPACE_6))
        .pt(px(tokens::SPACE_2))
        .pb(px(tokens::SPACE_3))
        .gap(px(2.0))
        .bg_linear(deg(180.0))
        .gradient_from(ui::player_scrim_clear())
        .gradient_via(ui::player_scrim_mid())
        .gradient_to(ui::player_scrim_strong())
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(tokens::SPACE_3))
                .child(
                    text(move || clock(c_pos_txt.displayed_position()))
                        .w(px(56.0))
                        .text_size(px(tokens::TEXT_SM))
                        .font_family(tokens::font_mono)
                        .tabular_nums()
                        .text_shadow(ui::text_halo())
                        .text_color(tokens::accent),
                )
                .child(
                    view()
                        .test_id("seek-bar")
                        .flex_1()
                        .on_layout(move |bounds: &Bounds<Points>| {
                            c_layout.seek_bounds.set(*bounds);
                        })
                        .on_mouse_move(move |ev: &MouseEvent| {
                            let win_w = window().width.0;
                            c_hover.update_seek_hover(ev.position.x.0, ev.page_position, win_w);
                        })
                        .on_mouse_leave(move |_: &MouseEvent| {
                            c_leave.hide_seek_preview();
                        })
                        .child(
                            ui::slider()
                                .accessibility_label("播放进度")
                                .min(0.0)
                                .max(move || c_seek_max.player_state.get().duration.max(1.0))
                                .step(0.25)
                                .disabled(move || !c_seek_dis.player_state.get().loaded)
                                .value(move || {
                                    SliderValue::Single(c_seek_val.displayed_position())
                                })
                                .on_change(move |val: &SliderValue| {
                                    if let SliderValue::Single(target) = *val {
                                        c_seek_chg.scrub_to(target);
                                    }
                                })
                                .on_change_end(move |val: &SliderValue| {
                                    if let SliderValue::Single(target) = *val {
                                        c_seek_end.commit_scrub(target);
                                    }
                                }),
                        )
                        .child(ui::seek_ruler_ticks(21)),
                )
                .child(
                    text(move || clock(c_dur_txt.player_state.get().duration))
                        .w(px(56.0))
                        .text_right()
                        .text_size(px(tokens::TEXT_SM))
                        .font_family(tokens::font_mono)
                        .tabular_nums()
                        .text_shadow(ui::text_halo())
                        .text_color(tokens::secondary),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(tokens::SPACE_2))
                .child(glyph_button(
                    || MediaGlyph::SkipBack,
                    "上一视频",
                    || false,
                    || false,
                    move || c_prev.next(-1),
                ))
                .child(glyph_button(
                    || MediaGlyph::Rewind10,
                    "后退 10 秒",
                    || false,
                    || false,
                    move || c_rew.seek_by(-10.0),
                ))
                .child(primary_glyph_button(
                    move || {
                        let s = c_play_icon.player_state.get();
                        if s.paused || s.ended || !s.loaded {
                            MediaGlyph::Play
                        } else {
                            MediaGlyph::Pause
                        }
                    },
                    move || {
                        let s = c_play_lbl.player_state.get();
                        if s.paused || s.ended {
                            "播放".into()
                        } else {
                            "暂停".into()
                        }
                    },
                    move || c_play_dis.current.get().is_none(),
                    c_play_act.play_toggle_tick,
                    move || c_play_act.toggle_play(),
                ))
                .child(glyph_button(
                    || MediaGlyph::Forward10,
                    "前进 10 秒",
                    || false,
                    || false,
                    move || c_fwd.seek_by(10.0),
                ))
                .child(glyph_button(
                    || MediaGlyph::SkipForward,
                    "下一视频",
                    || false,
                    || false,
                    move || c_next.next(1),
                ))
                .child(view().flex_1())
                .child(glyph_button(
                    move || {
                        if c_mute_icon.player_state.get().muted {
                            MediaGlyph::Mute
                        } else {
                            MediaGlyph::Volume
                        }
                    },
                    "静音切换",
                    move || c_mute_act.player_state.get().muted,
                    || false,
                    {
                        let c = ctrl_clone_for(&c_vol_val);
                        move || c.cycle_mute()
                    },
                ))
                .child(
                    view().w(px(88.0)).child(
                        ui::slider()
                            .accessibility_label("音量")
                            .min(0.0)
                            .max(100.0)
                            .step(1.0)
                            .value(move || {
                                SliderValue::Single(c_vol_val.player_state.get().volume)
                            })
                            .on_change(move |val: &SliderValue| {
                                if let SliderValue::Single(v) = *val {
                                    c_vol_chg.set_volume(v);
                                }
                            }),
                    ),
                )
                .child(
                    text(move || format!("{:.0}%", c_vol_txt.player_state.get().volume))
                        .w(px(36.0))
                        .text_right()
                        .text_size(px(tokens::TEXT_XS))
                        .font_family(tokens::font_mono)
                        .tabular_nums()
                        .text_shadow(ui::text_halo())
                        .text_color(tokens::secondary),
                )
                .child(
                    view().w(px(82.0)).child(ui::select(
                        speed_items,
                        move || Some(format_speed_key(c_spd_val.player_state.get().speed)),
                        "1×",
                        "播放速度",
                        move |val: &SharedString| {
                            if let Ok(spd) = val.as_ref().parse::<f64>() {
                                c_spd_chg.set_speed(spd);
                            }
                        },
                    )),
                )
                .child(panel_toggle_button(
                    MediaGlyph::Subtitles,
                    "字幕与音轨",
                    tracks_visible,
                ))
                .child(glyph_button(
                    || MediaGlyph::Camera,
                    "视频截图",
                    || false,
                    move || !c_shot_dis.player_state.get().loaded,
                    move || c_shot.take_screenshot(),
                ))
                .child(glyph_button(
                    || MediaGlyph::Repeat,
                    "循环队列",
                    move || c_rep_on.repeat.get(),
                    || false,
                    move || c_rep.repeat.update(|v| *v = !*v),
                ))
                .child(glyph_button(
                    move || {
                        if c_fs_icon.fullscreen.get() {
                            MediaGlyph::Minimize
                        } else {
                            MediaGlyph::Maximize
                        }
                    },
                    "全屏",
                    || false,
                    || false,
                    move || c_fs.toggle_fullscreen(),
                )),
        )
}

fn panel_toggle_button(
    glyph: MediaGlyph,
    label: &'static str,
    visible: Signal<bool>,
) -> impl IntoElement {
    let toggle_motion = motion();
    let was_open = stored(visible.get_untracked());

    effect(move || {
        let open = visible.get();
        untracked(|| {
            if was_open.replace(open) != open {
                let _ = toggle_motion.play(ui::toggle_bounce_spec());
            }
        });
    });

    view().bind_motion(&toggle_motion).child(
        view()
            .size(px(tokens::CONTROL_MD))
            .items_center()
            .justify_center()
            .rounded(px(ui::RADIUS_FULL))
            .border(px(tokens::BORDER))
            .border_color(move || {
                if visible.get() {
                    ui::control_active_border()
                } else {
                    AdaptiveColor::TRANSPARENT
                }
            })
            .bg(move || {
                if visible.get() {
                    ui::control_active_bg()
                } else {
                    AdaptiveColor::TRANSPARENT
                }
            })
            .cursor_pointer()
            .transition()
            .style_with(move |s| ui::apply_spring_ease(s, ui::spring_snappy()))
            .focus_visible(|s| s.border_color(ui::glass_accent_bright()))
            .hover(|s| s.bg(ui::control_hover_bg()).scale(1.08))
            .active(|s| s.bg(ui::control_pressed_bg()).scale(0.90))
            .accessible(true)
            .role(AccessibilityRole::Button)
            .label(label)
            .on_press(move |_: &PressEvent| visible.update(|v| *v = !*v))
            .child(
                view()
                    .text_color(ui::control_fg())
                    .transition_colors()
                    .style_with(move |s| ui::apply_spring_ease(s, ui::spring_snappy()))
                    .child(media_svg(glyph, 15.0)),
            ),
    )
}

fn ctrl_clone_for(c: &VetraController) -> VetraController {
    c.clone()
}

fn format_speed_key(speed: f64) -> SharedString {
    for candidate in [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0] {
        if (speed - candidate).abs() < 0.03 {
            return if (candidate.fract()).abs() < 0.001 {
                format!("{}", candidate as i32).into()
            } else {
                format!("{candidate}").into()
            };
        }
    }
    "1".into()
}

fn build_seek_preview_overlay(ctrl: VetraController) -> impl IntoElement {
    let c_pos = ctrl.clone();
    let c_lbl = ctrl;

    overlay().child(
        view()
            .absolute()
            .left(move || px(c_pos.preview_x.get()))
            .top(move || px(c_pos.preview_y.get()))
            .w(px(224.0))
            .p(px(tokens::SPACE_2))
            .gap(px(tokens::SPACE_1))
            .rounded(px(ui::RADIUS_XL))
            .bg(ui::glass_popover_bg())
            .bg_linear(deg(155.0))
            .gradient_from(ui::glass_sheen_from())
            .gradient_to(ui::glass_sheen_to())
            .border(px(tokens::BORDER))
            .border_color(ui::glass_border_strong())
            .shadow(ui::popover_shadow())
            .pointer_events(PointerEvents::None)
            .child(
                view()
                    .w(px(206.0))
                    .h(px(116.0))
                    .rounded(px(ui::RADIUS_MD))
                    .bg(tokens::background)
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .accessible(true)
                    .label("进度预览画面")
                    .child(nsh_core::prelude::native("vetra.preview").w(px(206.0)).h(px(116.0))),
            )
            .child(
                view().items_center().child(
                    text(move || c_lbl.preview_time_label())
                        .text_size(px(tokens::TEXT_SM))
                        .font_family(tokens::font_mono)
                        .tabular_nums()
                        .text_shadow(ui::text_halo())
                        .text_color(tokens::accent),
                ),
            ),
    )
}

// ---- Mini Player & Settings View ------------------------------------------

fn build_mini_player(ctrl: VetraController) -> impl IntoElement {
    let c_icon = ctrl.clone();
    let c_toggle = ctrl.clone();
    let c_title = ctrl.clone();
    let c_time = ctrl.clone();
    let c_back = ctrl.clone();
    let c_stop = ctrl;

    view()
        .px(px(tokens::SPACE_6))
        .pb(px(tokens::SPACE_4))
        .pt(px(tokens::SPACE_2))
        .child(
            view()
                .h(px(68.0))
                .px(px(tokens::SPACE_4))
                .flex_row()
                .items_center()
                .gap(px(tokens::SPACE_3))
                .rounded(px(ui::RADIUS_GLASS))
                .bg(ui::glass_island_bg())
                .bg_linear(deg(155.0))
                .gradient_from(ui::glass_sheen_from())
                .gradient_via(ui::glass_sheen_via())
                .gradient_to(ui::glass_sheen_to())
                .border(px(tokens::BORDER))
                .border_color(ui::glass_border_strong())
                .shadow(ui::glass_island_shadow())
                .child(primary_glyph_button(
                    move || {
                        let s = c_icon.player_state.get();
                        if s.paused || s.ended {
                            MediaGlyph::Play
                        } else {
                            MediaGlyph::Pause
                        }
                    },
                    || "迷你播放器播放暂停".into(),
                    || false,
                    c_toggle.play_toggle_tick,
                    move || c_toggle.toggle_play(),
                ))
                .child(
                    view()
                        .flex_1()
                        .h_full()
                        .min_w(px(0.0))
                        .justify_center()
                        .gap(px(2.0))
                        .cursor_pointer()
                        .accessible(true)
                        .role(AccessibilityRole::Button)
                        .label("返回正在播放")
                        .test_id("mini-player-open")
                        .on_press(move |_: &PressEvent| c_back.navigate_hub(HubPage::Player))
                        .child(
                            text(move || {
                                if let Some(curr) = c_title.current.get() {
                                    return SharedString::from(curr.title);
                                }
                                SharedString::from("正在播放")
                            })
                            .text_size(px(tokens::TEXT_MD))
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .text_color(tokens::bright),
                        )
                        .child(
                            text(move || {
                                let s = c_time.player_state.get();
                                format!("{} / {}", clock(s.position), clock(s.duration))
                            })
                            .text_size(px(tokens::TEXT_XS))
                            .font_family(tokens::font_mono)
                            .tabular_nums()
                            .text_color(tokens::secondary),
                        ),
                )
                .child(
                    view()
                        .size(px(tokens::CONTROL_MD))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .rounded(px(ui::RADIUS_FULL))
                        .border(px(tokens::BORDER))
                        .border_color(AdaptiveColor::TRANSPARENT)
                        .bg(AdaptiveColor::TRANSPARENT)
                        .cursor_pointer()
                        .transition()
                        .style_with(move |s| ui::apply_spring_ease(s, ui::spring_snappy()))
                        .hover(|s| {
                            s.bg(ui::control_hover_bg())
                                .border_color(ui::control_hover_border())
                                .scale(1.06)
                        })
                        .active(|s| s.bg(ui::control_pressed_bg()).scale(0.92))
                        .focus_visible(|s| s.border_color(tokens::focus_border))
                        .accessible(true)
                        .role(AccessibilityRole::Button)
                        .label("关闭播放")
                        .test_id("mini-player-close")
                        .on_press(move |_: &PressEvent| c_stop.stop_playback())
                        .child(om::icon(IconName::X).size(15.0).text_color(ui::control_fg())),
                ),
        )
}

/// Stable test ids for the per-folder remove buttons (`settings-remove-folder-{idx}`).
const FOLDER_REMOVE_IDS: [&str; 8] = [
    "settings-remove-folder-0",
    "settings-remove-folder-1",
    "settings-remove-folder-2",
    "settings-remove-folder-3",
    "settings-remove-folder-4",
    "settings-remove-folder-5",
    "settings-remove-folder-6",
    "settings-remove-folder-7",
];

fn build_settings_view(ctrl: VetraController) -> impl IntoElement {
    let ctrl_tabs = ctrl.clone();
    let ctrl_content = ctrl.clone();

    let scroll_ref = element_ref();
    ui::bind_scroll_to_top(scroll_ref, ctrl.scroll_top_tick);

    ui::smooth_scroll_with_back_to_top(
        scroll_ref,
        Some("settings-scroll"),
        view()
            .p(px(tokens::SPACE_6))
            .gap(px(tokens::SPACE_4))
            .max_w(px(760.0))
            .child(
                view()
                    .gap(px(tokens::SPACE_1))
                    .child(om::heading("设置"))
                    .child(om::caption("按你的方式，定制你的放映室。")),
            )
            .child(build_settings_tab_bar(&ctrl_tabs))
            .child(dynamic(move || {
                let tab = ctrl_content.settings_tab.get();
                let tab: &str = tab.as_ref();
                match tab {
                    "外观" => build_settings_appearance(ctrl_content.clone()).into_element(),
                    "快捷键" => build_settings_shortcuts().into_element(),
                    "高级" => build_settings_advanced(ctrl_content.clone()).into_element(),
                    _ => build_settings_basic(ctrl_content.clone()).into_element(),
                }
            })),
    )
}

fn build_settings_tab_bar(ctrl: &VetraController) -> impl IntoElement {
    let tab_button = |label: &'static str, test_id: &'static str| {
        let c_active = ctrl.clone();
        let c_press = ctrl.clone();
        ui::settings_tab_button(
            label,
            test_id,
            move || c_active.settings_tab.get().as_ref() == label,
            move || c_press.set_settings_tab(label),
        )
        .into_element()
    };

    view()
        .flex_row()
        .self_start()
        .items_center()
        .gap(px(tokens::SPACE_1))
        .p(px(tokens::SPACE_1))
        .rounded(px(ui::RADIUS_FULL))
        .bg(ui::glass_card_bg())
        .bg_linear(deg(155.0))
        .gradient_from(ui::glass_sheen_from())
        .gradient_via(ui::glass_sheen_via())
        .gradient_to(ui::glass_sheen_to())
        .border(px(tokens::BORDER))
        .border_color(ui::glass_border())
        .shadow(ui::glass_pill_shadow())
        .children([
            tab_button("基础", "settings-tab-basic"),
            tab_button("外观", "settings-tab-appearance"),
            tab_button("快捷键", "settings-tab-shortcuts"),
            tab_button("高级", "settings-tab-advanced"),
        ])
}

fn build_settings_basic(ctrl: VetraController) -> impl IntoElement {
    let c_add = ctrl.clone();
    let c_add_dis = ctrl.clone();
    let c_rescan = ctrl.clone();
    let c_rescan_dis = ctrl.clone();
    let c_folders = ctrl.clone();
    let c_dir = ctrl.clone();
    let c_change = ctrl.clone();
    let c_reset_dir = ctrl.clone();
    let c_reset_dir_dis = ctrl.clone();
    let c_toggle_val = ctrl.clone();
    let c_toggle_set = ctrl;

    let library_panel = ui::glass_panel("媒体库位置")
        .child(om::caption(
            "管理本地视频文件夹。启动时自动扫描新增视频，移除位置仅从媒体库移除该目录下视频，不删除原文件。",
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(tokens::SPACE_2))
                .py(px(tokens::SPACE_1))
                .child(ui::action_button(
                    "添加文件夹",
                    Some("settings-add-folder"),
                    ui::ActionButtonVariant::TintedPrimary,
                    ui::ActionIconHover::Lift,
                    media_svg(MediaGlyph::FolderPlus, 15.0),
                    move || c_add_dis.busy.get(),
                    move || c_add.pick_library_folder(),
                ))
                .child(ui::action_button(
                    "重新扫描",
                    Some("settings-rescan-folders"),
                    ui::ActionButtonVariant::Secondary,
                    ui::ActionIconHover::Spin,
                    media_svg(MediaGlyph::RefreshCw, 15.0),
                    move || {
                        c_rescan_dis.busy.get()
                            || c_rescan_dis.settings.get().library_folders.is_empty()
                    },
                    move || c_rescan.rescan_library_folders(),
                )),
        )
        .child(dynamic(move || {
            let folders = c_folders.settings.get().library_folders;
            if folders.is_empty() {
                view()
                    .px(px(tokens::SPACE_3))
                    .py(px(tokens::SPACE_3))
                    .rounded(px(ui::RADIUS_LG))
                    .bg(ui::glass_subtle_bg())
                    .border(px(tokens::BORDER))
                    .border_color(ui::glass_hairline())
                    .child(om::caption(
                        "尚未添加媒体库位置。点击「添加文件夹」开始管理你的视频目录。",
                    ))
                    .into_element()
            } else {
                let c = c_folders.clone();
                view()
                    .gap(px(tokens::SPACE_2))
                    .children(folders.into_iter().enumerate().map(move |(idx, folder)| {
                        build_settings_folder_row(c.clone(), idx, folder)
                    }))
                    .into_element()
            }
        }));

    let screenshot_panel = ui::glass_panel("截图 / 帧捕获")
        .child(dynamic(move || {
            let settings = c_dir.settings.get();
            let dir = c_dir.effective_screenshot_dir().display().to_string();
            let is_default = !settings.is_custom_screenshot_dir();
            view()
                .flex_row()
                .items_center()
                .gap(px(tokens::SPACE_3))
                .px(px(tokens::SPACE_3))
                .py(px(tokens::SPACE_2 + 2.0))
                .rounded(px(ui::RADIUS_LG))
                .bg(ui::glass_inset_bg())
                .border(px(tokens::BORDER))
                .border_color(ui::glass_hairline())
                .child(
                    view()
                        .flex_shrink_0()
                        .text_color(tokens::secondary)
                        .child(media_svg(MediaGlyph::Camera, 15.0)),
                )
                .child(
                    text(dir)
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .font_family(tokens::font_mono)
                        .text_size(px(tokens::TEXT_SM))
                        .text_color(tokens::foreground),
                )
                .child(when(
                    move || is_default,
                    move || {
                        om::badge("默认")
                            .outline(true)
                            .rounded(px(ui::RADIUS_FULL))
                            .px(px(tokens::SPACE_2))
                            .self_center()
                    },
                ))
                .into_element()
        }))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(tokens::SPACE_2))
                .py(px(tokens::SPACE_1))
                .child(ui::action_button(
                    "更改位置",
                    Some("settings-change-screenshot-dir"),
                    ui::ActionButtonVariant::Secondary,
                    ui::ActionIconHover::Lift,
                    om::icon(IconName::Folder).size(14.0),
                    || false,
                    move || c_change.pick_screenshot_dir(),
                ))
                .child(ui::action_button(
                    "恢复默认",
                    Some("settings-reset-screenshot-dir"),
                    ui::ActionButtonVariant::Secondary,
                    ui::ActionIconHover::Spin,
                    media_svg(MediaGlyph::RotateCcw, 14.0),
                    move || !c_reset_dir_dis.settings.get().is_custom_screenshot_dir(),
                    move || c_reset_dir.set_screenshot_dir(None),
                )),
        )
        .child(ui::settings_row(
            "每次保存时询问位置",
            "关闭时点击视频截图直接静默保存到上方目录；开启后每次弹窗选择保存路径。",
            om::switch("")
                .test_id("settings-screenshot-ask-toggle")
                .accessibility_label(Some(SharedString::from("每次保存时询问位置")))
                .checked(move || c_toggle_val.settings.get().screenshot_ask_every_time)
                .on_change(move |v: &bool| c_toggle_set.set_screenshot_ask_every_time(*v)),
        ));

    view()
        .gap(px(tokens::SPACE_4))
        .child(library_panel)
        .child(screenshot_panel)
}

fn build_settings_folder_row(ctrl: VetraController, idx: usize, folder: String) -> impl IntoElement {
    let remove_path = folder.clone();
    let remove_id = FOLDER_REMOVE_IDS[idx.min(FOLDER_REMOVE_IDS.len() - 1)];

    view()
        .flex_row()
        .items_center()
        .gap(px(tokens::SPACE_3))
        .pl(px(tokens::SPACE_3))
        .pr(px(tokens::SPACE_2))
        .py(px(tokens::SPACE_2))
        .rounded(px(ui::RADIUS_LG))
        .bg(ui::glass_inset_bg())
        .border(px(tokens::BORDER))
        .border_color(ui::glass_hairline())
        .child(
            view()
                .flex_shrink_0()
                .text_color(tokens::secondary)
                .child(om::icon(IconName::Folder).size(14.0)),
        )
        .child(
            text(folder)
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .font_family(tokens::font_mono)
                .text_size(px(tokens::TEXT_SM))
                .text_color(tokens::foreground),
        )
        .child(ui::action_button(
            "移除",
            Some(remove_id),
            ui::ActionButtonVariant::Secondary,
            ui::ActionIconHover::Tilt,
            media_svg(MediaGlyph::Trash2, 14.0),
            || false,
            move || ctrl.remove_library_folder(&remove_path),
        ))
}

fn build_settings_appearance(ctrl: VetraController) -> impl IntoElement {
    ui::glass_panel("应用主题")
        .child(om::caption(
            "遵循黑白双舞台液态玻璃规范；选择「跟随系统」将实时同步 Omarchy 当前主题的深浅模式。",
        ))
        .child(
            view()
                .flex_row()
                .gap(px(tokens::SPACE_3))
                .pt(px(tokens::SPACE_1))
                .child(theme_option_card(
                    ctrl.clone(),
                    settings::AppTheme::System,
                    MediaGlyph::Monitor,
                    "跟随系统",
                    "同步 Omarchy 深浅",
                    "settings-theme-system",
                ))
                .child(theme_option_card(
                    ctrl.clone(),
                    settings::AppTheme::Dark,
                    MediaGlyph::Moon,
                    "深色",
                    "深黑 #050608 舞台",
                    "settings-theme-dark",
                ))
                .child(theme_option_card(
                    ctrl,
                    settings::AppTheme::Light,
                    MediaGlyph::Sun,
                    "浅色",
                    "冷白 #F8F9FB 舞台",
                    "settings-theme-light",
                )),
        )
}

fn theme_option_card(
    ctrl: VetraController,
    theme: settings::AppTheme,
    glyph: MediaGlyph,
    title: &'static str,
    subtitle: &'static str,
    test_id: &'static str,
) -> impl IntoElement {
    let c_active = ctrl.clone();
    let active = computed(move || c_active.settings.get().theme == theme);

    nsh_base::button()
        .test_id(test_id)
        .selected(move || active.get())
        .accessibility_label(Some(SharedString::from(title)))
        .on_press(move || ctrl.set_app_theme(theme))
        .flex_1()
        .min_w(px(0.0))
        .rounded(px(ui::RADIUS_XL))
        .border(px(tokens::BORDER))
        .border_color(ui::glass_border())
        .bg(ui::glass_subtle_bg())
        .cursor_pointer()
        .transition()
        .style_with(move |s| ui::apply_spring_ease(s, ui::spring_snappy()))
        .hover(|s| {
            s.bg(ui::control_hover_bg())
                .border_color(ui::glass_border_strong())
        })
        .active(|s| s.bg(ui::control_pressed_bg()).scale(0.97))
        .focus_visible(|s| {
            s.outline(px(tokens::FOCUS_BORDER))
                .outline_color(ui::glass_accent())
                .border_color(ui::glass_focus_border())
        })
        .selected_style(|s| {
            s.bg(ui::control_active_bg())
                .border_color(ui::glass_focus_border())
                .shadow(ui::glass_pill_shadow())
        })
        .child(
            view()
                .w_full()
                .flex_1()
                .items_center()
                .gap(px(tokens::SPACE_2))
                .px(px(tokens::SPACE_3))
                .py(px(tokens::SPACE_4))
                .child(
                    view()
                        .text_color(move || {
                            if active.get() {
                                ui::glass_accent()
                            } else {
                                tokens::secondary()
                            }
                        })
                        .child(media_svg(glyph, 22.0)),
                )
                .child(
                    text(title)
                        .text_size(px(tokens::TEXT_MD))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens::bright),
                )
                .child(
                    text(subtitle)
                        .text_size(px(tokens::TEXT_XS))
                        .text_color(tokens::secondary),
                ),
        )
}

fn build_settings_shortcuts() -> impl IntoElement {
    let shortcuts: &[(&str, &str)] = &[
        ("打开视频", "mod-o"),
        ("添加文件夹", "mod-shift-o"),
        ("播放 / 暂停", "space"),
        ("播放 / 暂停（备用）", "k"),
        ("后退 / 前进 5 秒", "left"),
        ("调节音量", "up"),
        ("静音切换", "m"),
        ("视频截图", "s"),
        ("全屏切换", "f"),
        ("退出全屏 / 返回视频库", "esc"),
    ];

    ui::glass_panel("键盘快捷键").children(shortcuts.iter().map(|&(label, chord)| {
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .py(px(tokens::SPACE_1))
            .child(om::body(label))
            .child(ui::shortcut(chord))
    }))
}

fn build_settings_advanced(ctrl: VetraController) -> impl IntoElement {
    let data_dir_display = ctrl.data_dir.display().to_string();
    let c_clear = ctrl.clone();
    let c_reset = ctrl;

    view()
        .gap(px(tokens::SPACE_4))
        .child(
            ui::glass_panel("播放与隐私")
                .child(om::body(
                    "播放进度每 5 秒及退出时原子保存；下次打开自动续播。视频文件始终保留在原位置。",
                ))
                .child(om::caption(
                    "纯 Rust NSH 液态玻璃界面 · libmpv 双实例（主播放 + 独立抢占式取帧）",
                ))
                .child(
                    om::code(format!("状态目录：{data_dir_display}"))
                        .rounded(px(ui::RADIUS_MD))
                        .px(px(tokens::SPACE_2))
                        .py(px(2.0)),
                ),
        )
        .child(
            ui::glass_panel("维护与重置")
                .child(ui::settings_row(
                    "清理缩略图缓存",
                    "删除已缓存的视频封面缩略图，下次浏览媒体库时自动重新生成。",
                    ui::action_button(
                        "清理缓存",
                        Some("settings-clear-thumbs"),
                        ui::ActionButtonVariant::Secondary,
                        ui::ActionIconHover::Tilt,
                        media_svg(MediaGlyph::Trash2, 14.0),
                        || false,
                        move || c_clear.clear_thumbnail_cache(),
                    ),
                ))
                .child(ui::settings_row(
                    "恢复默认设置",
                    "将主题、媒体库位置与截图保存设置重置为默认值（不会删除已导入的视频或磁盘文件）。",
                    ui::action_button(
                        "恢复默认",
                        Some("settings-reset-settings"),
                        ui::ActionButtonVariant::Secondary,
                        ui::ActionIconHover::Spin,
                        media_svg(MediaGlyph::RotateCcw, 14.0),
                        || false,
                        move || c_reset.reset_settings(),
                    ),
                )),
        )
        .child(om::caption(concat!(
            "Vetra ",
            env!("CARGO_PKG_VERSION"),
            " · 把时间留给好故事。"
        )))
}
