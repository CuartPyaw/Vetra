//! Headless UI integration tests exercising Vetra's `nsh-omarchy` views,
//! sidebar navigation, search, favorites persistence, play queue, tracks bar,
//! and mini player without opening an OS window.

use std::{fs, process::Command, sync::Mutex, time::{Duration, Instant}};

use chrono::Utc;
use vetra::{
    library::{Library, Media},
    player_bridge::{active_bridge, active_preview_bridge},
    settings::AppSettings,
    state::{LaunchConfig, LaunchIntent, NonEmptyPaths, set_test_config},
};
use nsh_core::prelude::{point, px, size};
use nsh_engine::EngineConfig;
use nsh_testing::{DragOptions, Headless, windowed_root};

static UI_LOCK: Mutex<()> = Mutex::new(());

fn start_headless(cfg: LaunchConfig) -> Headless {
    set_test_config(Some(cfg));
    let mut engine_cfg = EngineConfig::new(windowed_root::<vetra::App>());
    engine_cfg.viewport = size(px(1280.0), px(840.0));
    engine_cfg.environment.os = nsh_core::platform::Os::Linux;
    engine_cfg.environment.idiom = nsh_core::platform::Idiom::Desktop;
    engine_cfg.ui_sets = vec![
        nsh_base::registry(),
        nsh_omarchy::registry(),
        vetra::registry(),
    ];
    Headless::start(engine_cfg).expect("start headless Vetra")
}

#[test]
fn empty_library_sidebar_navigation_and_settings() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("tempdir");

    let mut app = start_headless(LaunchConfig {
        data_dir: dir.path().to_path_buf(),
        intent: LaunchIntent::OpenHub,
        silent: true,
        enable_mpv: false,
    });

    app.wait_for("text:这里，还缺一部好片。")
        .expect("empty library state");
    assert!(!app.shows("首页"));
    assert!(app.shows("全部视频"));
    assert!(app.shows("你的所有视频，井井有条。"));
    assert!(!app.shows("好故事，值得一块好银幕。"));
    assert!(app.shows("0 个本地视频"));
    assert!(app.screen().matches("id:add-folder-btn").unwrap());
    assert!(app.screen().matches("id:open-video-btn").unwrap());
    assert!(!app.screen().matches("id:empty-add-folder-btn").unwrap());
    assert!(!app.screen().matches("id:empty-open-video-btn").unwrap());

    app.press("text:收藏").expect("navigate favorites");
    app.wait_for("text:收藏你想重温的片刻")
        .expect("empty favorites");
    assert!(app.screen().matches("id:add-folder-btn").unwrap());
    assert!(app.screen().matches("id:open-video-btn").unwrap());

    app.press("text:最近播放").expect("navigate recent");
    app.wait_for("text:播放后，这里会留下足迹")
        .expect("empty recent");
    assert!(app.screen().matches("id:add-folder-btn").unwrap());
    assert!(app.screen().matches("id:open-video-btn").unwrap());

    app.press("text:设置").expect("navigate settings");
    app.wait_for("text:媒体库位置").expect("basic tab library panel");
    app.wait(Duration::from_millis(250))
        .expect("settle sidebar pill glide and page enter animation");
    let settings_style = app
        .screen()
        .view_style("text:媒体库位置")
        .expect("read settings panel style")
        .expect("settings panel present");
    assert!(
        settings_style.effective_opacity > 0.98,
        "page enter animation should settle to full opacity, got {}",
        settings_style.effective_opacity
    );
    assert!(!app.shows("Omarchy 外观联动"));
    assert!(!app.shows("跟随系统主题"));
    assert!(!app.shows("Tokyo Night"));
    assert!(!app.shows("Flexoki Light"));
    assert!(app.shows("截图 / 帧捕获"));
    assert!(!app.shows("键盘快捷键"));

    app.press("id:settings-tab-shortcuts")
        .expect("open shortcuts tab");
    app.wait_for("text:键盘快捷键").expect("shortcuts panel");
    assert!(app.shows("退出全屏 / 返回视频库"));
    assert!(app.shows("space"));
    assert!(app.shows("esc"));

    app.press("id:settings-tab-advanced")
        .expect("open advanced tab");
    app.wait_for("text:播放与隐私").expect("advanced panel");
}

#[test]
fn library_cards_search_favorite_queue_player_and_mini_player() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("tempdir");
    let v1 = dir.path().join("星际穿越.mkv");
    let v2 = dir.path().join("千与千寻.mp4");
    fs::write(&v1, b"video1").expect("v1");
    fs::write(&v2, b"video2").expect("v2");

    let lib_path = dir.path().join("library.json");
    let mut lib = Library::load(&lib_path).expect("load empty");
    lib.merge(vec![
        Media {
            path: v1.to_string_lossy().into_owned(),
            title: "星际穿越".into(),
            size: 12_500_000,
            modified: Utc::now(),
            position: 65.0,
            duration: 300.0,
            last_played: None,
            favorite: false,
        },
        Media {
            path: v2.to_string_lossy().into_owned(),
            title: "千与千寻".into(),
            size: 8_400_000,
            modified: Utc::now(),
            position: 0.0,
            duration: 180.0,
            last_played: None,
            favorite: false,
        },
    ]);
    lib.save().expect("seed library.json");

    let mut app = start_headless(LaunchConfig {
        data_dir: dir.path().to_path_buf(),
        intent: LaunchIntent::OpenHub,
        silent: true,
        enable_mpv: false,
    });

    app.wait_for("text:2 个本地视频").expect("library count");
    assert!(app.shows("星际穿越"));
    assert!(app.shows("千与千寻"));
    assert!(app.shows("继续播放 · 01:05"));

    // Filter by search input.
    app.type_text("id:search-video", "千与").expect("type search");
    app.wait_for_gone("text:星际穿越", nsh_testing::WAIT)
        .expect("filtered out non-matching item");
    assert!(app.shows("千与千寻"));

    app.clear("id:search-video").expect("clear search");
    app.wait_for("text:星际穿越").expect("restored all items");

    // Enqueue item and verify rounded toast notification renders.
    app.press("加入队列 星际穿越").expect("enqueue item");
    app.wait_for("text:已加入播放队列")
        .expect("enqueue toast shown");

    // Toggle favorite and verify persistence on disk + Favorites tab.
    app.press("收藏 千与千寻").expect("toggle favorite");
    app.press("text:收藏").expect("open favorites");
    app.wait_for("text:我的收藏").expect("favorites section");
    app.wait_for_gone("text:星际穿越", nsh_testing::WAIT)
        .expect("outgoing library slot unmounts after depth exit");
    assert!(app.shows("千与千寻"));
    assert!(!app.shows("星际穿越"));

    let saved = Library::load(&lib_path).expect("reload saved library.json");
    assert!(saved.find(v2.to_str().unwrap()).unwrap().favorite);

    // Play item -> opens Now Playing with Play Queue hidden by default -> toggle Queue & Tracks -> Mini Player.
    app.press("播放 千与千寻").expect("play card");
    app.wait_for("label:播放队列")
        .expect("now playing queue toggle button");
    app.wait(Duration::from_millis(320))
        .expect("settle now playing depth push transition");
    let player_style = app
        .screen()
        .view_style("label:播放队列")
        .expect("read player header button style")
        .expect("player header button present");
    assert!(
        player_style.effective_opacity > 0.98,
        "now playing view should settle to full opacity after depth transition, got {}",
        player_style.effective_opacity
    );
    assert!(app.shows("1×"));
    assert!(
        !app.shows("浏览媒体库"),
        "play queue panel should be hidden by default"
    );

    // Toggle Play Queue open -> verify reveal + stagger entrance settle -> close -> re-open.
    app.press("label:播放队列").expect("open play queue");
    app.wait_for("text:浏览媒体库")
        .expect("play queue panel shown");
    assert!(app.shows("播放队列"));
    app.wait(Duration::from_millis(600))
        .expect("settle queue stagger entrance and horizontal reveal");
    let queue_footer_style = app
        .screen()
        .view_style("text:浏览媒体库")
        .expect("read queue footer style")
        .expect("queue footer present");
    assert!(
        queue_footer_style.effective_opacity > 0.98,
        "staggered queue footer should settle to full opacity, got {}",
        queue_footer_style.effective_opacity
    );

    app.press("label:播放队列").expect("close play queue");
    app.wait_for_gone("text:浏览媒体库", nsh_testing::WAIT)
        .expect("play queue collapsed and unmounted");

    app.press("label:播放队列").expect("re-open play queue");
    app.wait_for("text:浏览媒体库")
        .expect("play queue shown again after collapse");
    app.wait(Duration::from_millis(600))
        .expect("settle queue re-open animation");
    let queue_footer_reopen_style = app
        .screen()
        .view_style("text:浏览媒体库")
        .expect("read re-opened queue footer style")
        .expect("re-opened queue footer present");
    assert!(
        queue_footer_reopen_style.effective_opacity > 0.98,
        "re-opened queue footer should settle to full opacity, got {}",
        queue_footer_reopen_style.effective_opacity
    );

    app.press("播放速度").expect("open speed select");
    app.wait_for("text:1.5×").expect("speed option shown");
    app.press("text:1.5×").expect("select 1.5x speed");
    app.wait_for("text:1.5×").expect("speed updated");
    app.wait(Duration::from_millis(350)).expect("settle select value animation");
    let speed_style = app
        .screen()
        .view_style("text:1.5×")
        .expect("read speed text style")
        .expect("speed text present");
    assert!(
        speed_style.effective_opacity > 0.98,
        "selected value label should settle to full opacity, got {}",
        speed_style.effective_opacity
    );

    app.press("字幕与音轨").expect("toggle tracks panel");
    app.wait_for("text:添加外挂字幕").expect("tracks bar shown");
    assert!(app.shows("音轨"));
    assert!(app.shows("字幕"));
    assert!(app.shows("关闭"));
    app.wait_for("label:关闭音轨面板")
        .expect("close tracks button shown");
    app.wait(Duration::from_millis(600))
        .expect("settle stagger entrance and collapsible reveal");
    let close_style = app
        .screen()
        .view_style("label:关闭音轨面板")
        .expect("read close button style")
        .expect("close button present");
    assert!(
        close_style.effective_opacity > 0.98,
        "staggered close button should settle to full opacity, got {}",
        close_style.effective_opacity
    );

    // Open subtitle dropdown and verify options & closing work cleanly with animations.
    app.press("label:字幕").expect("open subtitle select");
    app.wait_for("role:option[关闭]")
        .expect("subtitle dropdown option shown");
    app.press("role:option[关闭]")
        .expect("select subtitle option");
    app.wait_for_gone("role:option[关闭]", nsh_testing::WAIT)
        .expect("subtitle dropdown closed with exit animation");

    // Close tracks bar via × button, verify exit/collapse unmounts content, then re-open.
    app.press("label:关闭音轨面板").expect("close tracks bar");
    app.wait_for_gone("text:添加外挂字幕", nsh_testing::WAIT)
        .expect("tracks bar collapsed and hidden");

    app.press("字幕与音轨").expect("re-open tracks panel");
    app.wait_for("text:添加外挂字幕")
        .expect("tracks bar shown again after collapse");
    assert!(app.shows("关闭"));

    app.press("返回媒体库").expect("back to library");
    app.wait_for("text:全部视频").expect("library view");
    app.wait_for("label:返回正在播放")
        .expect("mini player must appear");
    assert!(!app.shows("返回播放"), "redundant return button must be removed");

    app.press("label:返回正在播放")
        .expect("return from mini player to now playing");
    app.wait_for("text:播放队列")
        .expect("returned to now playing");
}

#[test]
fn seek_preview_overlay_shows_without_loading_text_and_receives_frame() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("tempdir");
    let video = dir.path().join("preview-colors.mkv");
    let video_str = video.to_str().expect("utf8");

    let out = Command::new("ffmpeg")
        .args([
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
            "-threads",
            "1",
            video_str,
        ])
        .output()
        .expect("ffmpeg must be installed");
    assert!(
        out.status.success(),
        "ffmpeg failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let lib_path = dir.path().join("library.json");
    let mut lib = Library::load(&lib_path).expect("load empty");
    lib.merge(vec![Media {
        path: video_str.to_owned(),
        title: "色彩测试".into(),
        size: fs::metadata(&video).expect("meta").len() as i64,
        modified: Utc::now(),
        position: 0.0,
        duration: 6.0,
        last_played: None,
        favorite: false,
    }]);
    lib.save().expect("seed library.json");

    let mut app = start_headless(LaunchConfig {
        data_dir: dir.path().to_path_buf(),
        intent: LaunchIntent::OpenHub,
        silent: true,
        enable_mpv: true,
    });

    app.wait_for("text:1 个本地视频").expect("library count");
    app.press("播放 色彩测试").expect("play test video");
    app.wait_for("text:00:06").expect("video loaded with duration");
    assert!(!app.shows("正在生成预览…"));
    assert!(!app.shows("预览不可用"));

    app.hover("id:seek-bar").expect("hover seek bar");
    app.wait_for("进度预览画面").expect("preview overlay shown");
    assert!(app.shows("00:03"));
    assert!(!app.shows("正在生成预览…"));
    assert!(!app.shows("预览不可用"));

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut got_lime = false;
    let mut last_px = None;
    while Instant::now() < deadline {
        app.wait(Duration::from_millis(40)).expect("pump frame");
        assert!(!app.shows("正在生成预览…"));
        assert!(!app.shows("预览不可用"));
        if let Some(frame) = active_preview_bridge().and_then(|b| b.latest_frame())
            && frame.width == 320
            && frame.height == 180
        {
            let img = frame.to_rgba_image();
            let px = img.get_pixel(160, 90).0;
            last_px = Some((frame.seq, px));
            if px[1] >= 180 && px[1] >= px[0] + 80 && px[1] >= px[2] + 80 {
                got_lime = true;
                break;
            }
        }
    }
    assert!(
        got_lime,
        "expected lime preview frame at middle of seek bar; last_px={last_px:?}, shows_00_03={}",
        app.shows("00:03")
    );

    app.hover("返回媒体库").expect("leave seek bar");
    app.wait_for_gone("进度预览画面", nsh_testing::WAIT)
        .expect("preview overlay hides on leave");

    if let Some(bridge) = active_bridge() {
        bridge.shutdown();
    }
    set_test_config(None);
}

#[test]
fn smooth_scroll_back_to_top_and_queue_reveal() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("tempdir");

    let lib_path = dir.path().join("library.json");
    let mut lib = Library::load(&lib_path).expect("load empty");
    let mut seeded = Vec::new();
    for i in 1..=20 {
        let path = dir.path().join(format!("video-{i:02}.mkv"));
        fs::write(&path, b"video").expect("seed video file");
        seeded.push(Media {
            path: path.to_string_lossy().into_owned(),
            title: format!("测试视频 {i:02}"),
            size: 10_000_000,
            modified: Utc::now() - chrono::Duration::seconds(i as i64),
            position: 0.0,
            duration: 120.0,
            last_played: None,
            favorite: false,
        });
    }
    lib.merge(seeded);
    lib.save().expect("seed 20-item library");

    let mut app = start_headless(LaunchConfig {
        data_dir: dir.path().to_path_buf(),
        intent: LaunchIntent::OpenHub,
        silent: true,
        enable_mpv: false,
    });

    app.wait_for("text:20 个本地视频").expect("20 videos loaded");
    // Resize after the own window mounts so library, settings (843pt tall), and queue all overflow past 240pt.
    app.set_viewport(size(px(1240.0), px(500.0)))
        .expect("resize viewport");
    assert!(
        !app.screen().matches("id:back-to-top").unwrap(),
        "back-to-top button should be unmounted at top of library"
    );

    // 1. Section header scrolls with content, and back-to-top button appears past 240px.
    let section_initial_y = app
        .screen()
        .layout("text:全部视频")
        .expect("read initial section layout")
        .expect("section layout present")
        .bounds
        .origin
        .y
        .0;

    app.scroll("id:library-scroll", px(420.0))
        .expect("scroll library down");
    app.wait_for("id:back-to-top")
        .expect("back-to-top button appears after scrolling past 240px");
    app.wait(Duration::from_millis(350))
        .expect("settle back-to-top entrance animation");
    let btn_style = app
        .screen()
        .view_style("id:back-to-top")
        .expect("read back-to-top style")
        .expect("back-to-top style present");
    assert!(
        btn_style.effective_opacity > 0.98,
        "back-to-top button should settle to full opacity, got {}",
        btn_style.effective_opacity
    );

    let section_scrolled_y = app
        .screen()
        .layout("text:全部视频")
        .expect("read scrolled section layout")
        .expect("section layout still present")
        .bounds
        .origin
        .y
        .0;
    assert!(
        section_scrolled_y < section_initial_y - 200.0,
        "section header should scroll upward with library content (initial={section_initial_y}, scrolled={section_scrolled_y})"
    );

    // Clicking back-to-top smoothly scrolls back to top and hides the button.
    app.press("id:back-to-top")
        .expect("press library back-to-top button");
    app.wait_for_gone("id:back-to-top", nsh_testing::WAIT)
        .expect("back-to-top button hides after returning to top");
    let section_returned_y = app
        .screen()
        .layout("text:全部视频")
        .expect("read returned section layout")
        .expect("section layout present after return")
        .bounds
        .origin
        .y
        .0;
    assert!(
        (section_returned_y - section_initial_y).abs() < 2.0,
        "section header should return to top (initial={section_initial_y}, returned={section_returned_y})"
    );

    // 2. Re-clicking the active sidebar nav item smoothly scrolls back to top.
    app.scroll("id:library-scroll", px(420.0))
        .expect("scroll library down again");
    app.wait_for("id:back-to-top")
        .expect("back-to-top shown before sidebar re-click");
    app.press("text:视频库")
        .expect("re-click active 视频库 sidebar item");
    app.wait_for_gone("id:back-to-top", nsh_testing::WAIT)
        .expect("re-clicking active sidebar item scrolls library back to top");

    // 3. Updating search query smoothly scrolls back to top without losing scroll view.
    app.scroll("id:library-scroll", px(420.0))
        .expect("scroll library down before search");
    app.wait_for("id:back-to-top")
        .expect("back-to-top shown before search");
    app.type_text("id:search-video", "测试视频")
        .expect("type search query matching all 20 items");
    app.wait_for_gone("id:back-to-top", nsh_testing::WAIT)
        .expect("changing search query scrolls library back to top");
    app.clear("id:search-video").expect("clear search");

    // 4. Settings page has back-to-top button and supports re-clicking active sidebar item.
    //    The default 基础 tab is ~640pt tall, so shrink the viewport height to ensure it
    //    overflows past the 240pt back-to-top threshold.
    app.set_viewport(size(px(1240.0), px(340.0)))
        .expect("resize viewport for settings scroll");
    app.press("text:设置")
        .expect("navigate to settings");
    app.wait_for("text:媒体库位置").expect("settings loaded");
    assert!(
        !app.screen().matches("id:back-to-top").unwrap(),
        "back-to-top should be unmounted at top of settings"
    );
    app.scroll("id:settings-scroll", px(320.0))
        .expect("scroll settings down");
    app.wait_for("id:back-to-top")
        .expect("settings back-to-top appears");
    app.press("id:back-to-top")
        .expect("press settings back-to-top");
    app.wait_for_gone("id:back-to-top", nsh_testing::WAIT)
        .expect("settings returns to top on button press");

    app.scroll("id:settings-scroll", px(320.0))
        .expect("scroll settings down again");
    app.wait_for("id:back-to-top")
        .expect("settings back-to-top shown again");
    app.press("text:设置")
        .expect("re-click active settings sidebar item");
    app.wait_for_gone("id:back-to-top", nsh_testing::WAIT)
        .expect("re-clicking active settings sidebar item scrolls back to top");

    // 5. Play queue auto-reveals the currently playing item on open and on track switch.
    app.set_viewport(size(px(1240.0), px(500.0)))
        .expect("restore viewport for library and queue");
    app.press("text:视频库").expect("navigate to library tab");
    app.wait_for("text:全部视频").expect("library tab loaded");
    app.scroll("id:library-scroll", px(900.0))
        .expect("scroll to reach video 18");
    app.press("播放 测试视频 18").expect("play video 18");
    app.wait_for("label:播放队列")
        .expect("entered now playing");

    app.press("label:播放队列").expect("open play queue");
    app.wait_for("text:浏览媒体库")
        .expect("queue panel mounted");
    app.wait(Duration::from_millis(600))
        .expect("settle queue reveal and auto-scroll to video 18");

    let item18_layout = app
        .screen()
        .layout("label:播放队列项 测试视频 18")
        .expect("read queue item 18 layout")
        .expect("queue item 18 present");
    assert!(
        !item18_layout.clipped,
        "opening play queue should reveal active item 18 into viewport, got {item18_layout:?}"
    );

    // Manually scroll queue back to top, then advance to video 19 -> should auto-reveal item 19.
    app.scroll("id:queue-scroll", px(-1200.0))
        .expect("manually scroll queue to top");
    let item19_before = app
        .screen()
        .layout("label:播放队列项 测试视频 19")
        .expect("read queue item 19 layout before next")
        .expect("queue item 19 present");
    assert!(
        item19_before.clipped,
        "item 19 should be clipped off-screen after scrolling queue to top"
    );

    app.press("label:下一视频").expect("advance to video 19");
    app.wait(Duration::from_millis(500))
        .expect("settle queue auto-reveal for video 19");
    let item19_after = app
        .screen()
        .layout("label:播放队列项 测试视频 19")
        .expect("read queue item 19 layout after next")
        .expect("queue item 19 present");
    assert!(
        !item19_after.clipped,
        "switching track while queue is open should reveal active item 19, got {item19_after:?}"
    );

    set_test_config(None);
}

#[test]
fn library_header_actions_alignment_scroll_invariance_and_search_clear() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("tempdir");
    let lib_path = dir.path().join("library.json");
    let mut lib = Library::load(&lib_path).expect("load empty");

    let mut media = Vec::new();
    for i in 1..=16 {
        let p = dir.path().join(format!("样片_{i:02}.mp4"));
        fs::write(&p, b"video").expect("write video");
        media.push(Media {
            path: p.to_string_lossy().into_owned(),
            title: format!("样片 {i:02}"),
            size: 3_200_000,
            modified: Utc::now(),
            position: 0.0,
            duration: 90.0,
            last_played: None,
            favorite: false,
        });
    }
    lib.merge(media);
    lib.save().expect("save library");

    let mut app = start_headless(LaunchConfig {
        data_dir: dir.path().to_path_buf(),
        intent: LaunchIntent::OpenHub,
        silent: true,
        enable_mpv: false,
    });

    app.wait_for("text:16 个本地视频").expect("library loaded");

    // 1. Add-folder and open-video live on the same horizontal row, same 32px height,
    //    ordered as [search] -> [添加文件夹] -> [打开视频].
    let search_bounds = app
        .screen()
        .layout("id:search-video")
        .expect("search layout")
        .expect("search present")
        .bounds;
    let folder_bounds = app
        .screen()
        .layout("id:add-folder-btn")
        .expect("add-folder layout")
        .expect("add-folder present")
        .bounds;
    let open_bounds = app
        .screen()
        .layout("id:open-video-btn")
        .expect("open-video layout")
        .expect("open-video present")
        .bounds;

    assert!(
        (folder_bounds.origin.y.0 - open_bounds.origin.y.0).abs() < 1.0,
        "添加文件夹 and 打开视频 should be aligned on the same row (folder_y={}, open_y={})",
        folder_bounds.origin.y.0,
        open_bounds.origin.y.0
    );
    assert!(
        (folder_bounds.size.height.0 - 32.0).abs() < 1.0
            && (open_bounds.size.height.0 - 32.0).abs() < 1.0,
        "header action buttons should use 32px CONTROL_LG height (folder_h={}, open_h={})",
        folder_bounds.size.height.0,
        open_bounds.size.height.0
    );
    assert!(
        search_bounds.origin.x.0 < folder_bounds.origin.x.0
            && folder_bounds.origin.x.0 < open_bounds.origin.x.0,
        "controls should be ordered left-to-right: search ({}) < add-folder ({}) < open-video ({})",
        search_bounds.origin.x.0,
        folder_bounds.origin.x.0,
        open_bounds.origin.x.0
    );

    // 2. Scrolling the library moves the section title, while both header action buttons stay fixed.
    let section_y_before = app
        .screen()
        .layout("text:全部视频")
        .expect("section layout")
        .expect("section present")
        .bounds
        .origin
        .y
        .0;

    app.scroll("id:library-scroll", px(420.0))
        .expect("scroll library down");
    app.wait_for("id:back-to-top")
        .expect("scrolled past back-to-top threshold");

    let section_y_after = app
        .screen()
        .layout("text:全部视频")
        .expect("section scrolled layout")
        .expect("section still present")
        .bounds
        .origin
        .y
        .0;
    let folder_after = app
        .screen()
        .layout("id:add-folder-btn")
        .expect("add-folder layout after scroll")
        .expect("add-folder still present")
        .bounds;
    let open_after = app
        .screen()
        .layout("id:open-video-btn")
        .expect("open-video layout after scroll")
        .expect("open-video still present")
        .bounds;

    assert!(
        section_y_after < section_y_before - 200.0,
        "section heading should scroll with content (before={section_y_before}, after={section_y_after})"
    );
    assert!(
        (folder_after.origin.y.0 - folder_bounds.origin.y.0).abs() < 0.5,
        "添加文件夹 must stay fixed while scrolling (before={}, after={})",
        folder_bounds.origin.y.0,
        folder_after.origin.y.0
    );
    assert!(
        (open_after.origin.y.0 - open_bounds.origin.y.0).abs() < 0.5,
        "打开视频 must stay fixed while scrolling (before={}, after={})",
        open_bounds.origin.y.0,
        open_after.origin.y.0
    );

    // 3. Inline search clear button appears on input and restores all videos when pressed.
    assert!(
        !app.screen().matches("id:clear-search").unwrap(),
        "clear-search button should be unmounted when search query is empty"
    );
    app.type_text("id:search-video", "01")
        .expect("type search query");
    app.wait_for("id:clear-search")
        .expect("clear-search button appears once query is non-empty");
    app.wait_for_gone("text:样片 02", nsh_testing::WAIT)
        .expect("non-matching item filtered out");
    assert!(app.shows("样片 01"));

    app.press("id:clear-search").expect("press clear-search");
    app.wait_for("text:样片 02")
        .expect("clearing search restores filtered items");
    app.wait_for_gone("id:clear-search", nsh_testing::WAIT)
        .expect("clear-search button hides after clearing query");

    // 4. Non-matching search shows empty-state clear button, which clears the search cleanly.
    app.type_text("id:search-video", "不存在的片名")
        .expect("type non-matching search query");
    app.wait_for("text:没有找到匹配的视频")
        .expect("empty search state shown");
    app.wait_for("id:empty-clear-search")
        .expect("empty-state clear-search button shown");
    app.press("id:empty-clear-search")
        .expect("press empty-state clear-search");
    app.wait_for("text:样片 01")
        .expect("empty-state clear restores library cards");

    set_test_config(None);
}

#[test]
fn depth_page_transitions_keep_library_chrome_fixed_and_settle_cleanly() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("tempdir");
    let v1 = dir.path().join("星际穿越.mkv");
    let v2 = dir.path().join("千与千寻.mp4");
    fs::write(&v1, b"video1").expect("v1");
    fs::write(&v2, b"video2").expect("v2");

    let lib_path = dir.path().join("library.json");
    let mut lib = Library::load(&lib_path).expect("load empty");
    lib.merge(vec![
        Media {
            path: v1.to_string_lossy().into_owned(),
            title: "星际穿越".into(),
            size: 12_500_000,
            modified: Utc::now(),
            position: 45.0,
            duration: 300.0,
            last_played: Some(Utc::now()),
            favorite: false,
        },
        Media {
            path: v2.to_string_lossy().into_owned(),
            title: "千与千寻".into(),
            size: 8_400_000,
            modified: Utc::now(),
            position: 0.0,
            duration: 180.0,
            last_played: None,
            favorite: true,
        },
    ]);
    lib.save().expect("seed library.json");

    let mut app = start_headless(LaunchConfig {
        data_dir: dir.path().to_path_buf(),
        intent: LaunchIntent::OpenHub,
        silent: true,
        enable_mpv: false,
    });

    app.wait_for("text:全部视频").expect("library loaded");

    let read_header_rect = |app: &Headless| {
        let header = app
            .screen()
            .layout("id:library-header")
            .expect("header layout")
            .expect("header present")
            .bounds;
        let search = app
            .screen()
            .layout("id:search-video")
            .expect("search layout")
            .expect("search present")
            .bounds;
        let folder = app
            .screen()
            .layout("id:add-folder-btn")
            .expect("folder layout")
            .expect("folder present")
            .bounds;
        let open = app
            .screen()
            .layout("id:open-video-btn")
            .expect("open layout")
            .expect("open present")
            .bounds;
        (header, search, folder, open)
    };

    let initial_chrome = read_header_rect(&app);

    // 1. Switch forward & backward across all 3 library tabs: fixed chrome stays stationary,
    //    outgoing sub-pages unmount cleanly, and incoming sub-pages settle to full opacity.
    for (tab_label, expected_section, gone_section) in [
        ("text:最近播放", "text:观看记录", "text:全部视频"),
        ("text:收藏", "text:我的收藏", "text:观看记录"),
        ("text:视频库", "text:全部视频", "text:我的收藏"),
    ] {
        app.press(tab_label).expect("switch library tab");
        app.wait_for(expected_section)
            .expect("incoming library section visible");
        app.wait_for_gone(gone_section, nsh_testing::WAIT)
            .expect("outgoing library section unmounted after exit");
        app.wait(Duration::from_millis(320))
            .expect("settle depth push spring");

        let current_chrome = read_header_rect(&app);
        assert!(
            (current_chrome.0.origin.y.0 - initial_chrome.0.origin.y.0).abs() < 0.5
                && (current_chrome.1.origin.x.0 - initial_chrome.1.origin.x.0).abs() < 0.5
                && (current_chrome.2.origin.x.0 - initial_chrome.2.origin.x.0).abs() < 0.5
                && (current_chrome.3.origin.x.0 - initial_chrome.3.origin.x.0).abs() < 0.5,
            "fixed library header chrome must not shift when switching to {tab_label}"
        );

        let style = app
            .screen()
            .view_style(expected_section)
            .expect("read incoming section style")
            .expect("incoming section present");
        assert!(
            style.effective_opacity > 0.98,
            "incoming section {expected_section} should settle to full opacity, got {}",
            style.effective_opacity
        );
    }

    // 2. Enter Now Playing -> leave to Library (mini-player reveals smoothly) ->
    //    rapid-switch across Settings, Now Playing, and Library -> no stale outgoing views remain.
    app.press("播放 千与千寻").expect("enter now playing");
    app.wait_for("label:播放队列").expect("player visible");
    app.wait_for_gone("text:全部视频", nsh_testing::WAIT)
        .expect("outgoing library domain unmounted");

    app.press("text:收藏").expect("leave player to favorites");
    app.wait_for("text:我的收藏").expect("favorites visible");
    app.wait_for("label:返回正在播放")
        .expect("mini-player smoothly revealed");
    app.wait(Duration::from_millis(340))
        .expect("settle mini-player reveal and domain depth transition");
    let mini_style = app
        .screen()
        .view_style("label:返回正在播放")
        .expect("mini-player style")
        .expect("mini-player present");
    assert!(
        mini_style.effective_opacity > 0.98,
        "mini-player should settle to full opacity, got {}",
        mini_style.effective_opacity
    );

    // Rapid cross-domain switches without intermediate settle waits.
    app.press("text:设置").expect("rapid -> settings");
    app.press("label:返回正在播放").expect("rapid -> player");
    app.press("text:视频库").expect("rapid -> library");

    app.wait_for("text:全部视频")
        .expect("final rapid destination library visible");
    app.wait_for_gone("text:媒体库位置", nsh_testing::WAIT)
        .expect("settings did not leak after rapid switch");
    app.wait_for_gone("label:播放队列", nsh_testing::WAIT)
        .expect("player did not leak after rapid switch");
    app.wait(Duration::from_millis(340))
        .expect("settle final depth transition");

    let final_style = app
        .screen()
        .view_style("text:全部视频")
        .expect("final library style")
        .expect("final library present");
    assert!(
        final_style.effective_opacity > 0.98,
        "final library view should settle cleanly, got {}",
        final_style.effective_opacity
    );

    // Returning to Now Playing collapses the mini-player cleanly.
    app.press("label:返回正在播放").expect("return to now playing");
    app.wait_for("label:播放队列")
        .expect("player restored from mini-player");
    app.wait_for_gone("label:返回正在播放", nsh_testing::WAIT)
        .expect("mini-player collapsed and unmounted");

    set_test_config(None);
}

#[test]
fn identical_library_tabs_do_not_jitter_or_remount_video_covers() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };

    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("tempdir");
    let v1 = dir.path().join("01-seek-preview-demo.mp4");
    let v2 = dir.path().join("02-color-chapters-demo.mp4");
    fs::write(&v1, b"video1").expect("v1");
    fs::write(&v2, b"video2").expect("v2");

    let t1 = Utc::now();
    let t2 = t1 - chrono::Duration::seconds(10);
    let lib_path = dir.path().join("library.json");
    let mut lib = Library::load(&lib_path).expect("load empty");
    lib.merge(vec![
        Media {
            path: v1.to_string_lossy().into_owned(),
            title: "01-seek-preview-demo".into(),
            size: 12_500_000,
            modified: t1,
            position: 17.0,
            duration: 60.0,
            last_played: Some(t1),
            favorite: false,
        },
        Media {
            path: v2.to_string_lossy().into_owned(),
            title: "02-color-chapters-demo".into(),
            size: 8_400_000,
            modified: t2,
            position: 15.0,
            duration: 18.0,
            last_played: Some(t2),
            favorite: false,
        },
    ]);
    lib.save().expect("seed library.json");

    // Seed thumbnail files so build_media_card mounts real ViewKind::Image covers.
    let thumbs_dir = dir.path().join("thumbnails");
    fs::create_dir_all(&thumbs_dir).expect("thumbs dir");
    let loaded_lib = Library::load(&lib_path).expect("reload lib");
    for item in &loaded_lib.items {
        let key = vetra::library::thumbnail_key(item);
        fs::write(thumbs_dir.join(format!("{key}.jpg")), b"\xff\xd8\xff\xd9").expect("dummy jpg");
    }

    let mut app = start_headless(LaunchConfig {
        data_dir: dir.path().to_path_buf(),
        intent: LaunchIntent::OpenHub,
        silent: true,
        enable_mpv: false,
    });

    let recording = Arc::new(AtomicBool::new(false));
    let image_creates = Arc::new(Mutex::new(0usize));
    let card_bounce_starts = Arc::new(Mutex::new(0usize));
    let card_horizontal_slides = Arc::new(Mutex::new(0usize));
    let rec_cb = Arc::clone(&recording);
    let img_cb = Arc::clone(&image_creates);
    let bounce_cb = Arc::clone(&card_bounce_starts);
    let horiz_cb = Arc::clone(&card_horizontal_slides);

    app.observe(move |_step, batch| {
        if !rec_cb.load(Ordering::Relaxed) {
            return;
        }
        for item in &batch.items {
            match item {
                nsh_core::MountItem::Create {
                    kind: nsh_core::ViewKind::Image,
                    ..
                } => {
                    *img_cb.lock().unwrap() += 1;
                }
                nsh_core::MountItem::Animation(nsh_core::animation::AnimationOp::Set {
                    value,
                    ..
                }) if (*value - 10.0).abs() < 0.01 => {
                    // Card in-place bounce sets TranslateY = +10.0
                    *bounce_cb.lock().unwrap() += 1;
                }
                nsh_core::MountItem::Animation(nsh_core::animation::AnimationOp::Set {
                    value,
                    ..
                }) if (*value - 20.0).abs() < 0.01 || (*value + 20.0).abs() < 0.01 => {
                    *horiz_cb.lock().unwrap() += 1;
                }
                _ => {}
            }
        }
    });

    app.wait_for("text:01-seek-preview-demo").expect("library loaded");
    app.wait_for("text:全部视频").expect("library section");
    assert!(app.shows("你的所有视频，井井有条。"));

    // Start recording while switching across 视频库 -> 最近播放 -> 视频库,
    // both of which show the exact same 2 video cards in the exact same order.
    recording.store(true, Ordering::Relaxed);

    for (tab_label, expected_subtitle, expected_section, gone_section) in [
        ("text:最近播放", "从上次停下的地方，继续。", "text:观看记录", "text:全部视频"),
        ("text:视频库", "你的所有视频，井井有条。", "text:全部视频", "text:观看记录"),
    ] {
        app.press(tab_label).expect("switch identical-content tab");
        app.wait_for(expected_section)
            .expect("incoming section title visible");
        app.wait_for_gone(gone_section, nsh_testing::WAIT)
            .expect("outgoing section title unmounted");
        app.wait(Duration::from_millis(360))
            .expect("settle in-place card bounce");
        assert!(app.shows(expected_subtitle));
        assert!(app.shows("01-seek-preview-demo"));
        assert!(app.shows("02-color-chapters-demo"));
        let card_style = app
            .screen()
            .view_style("text:01-seek-preview-demo")
            .expect("read card style")
            .expect("card present");
        assert!(
            card_style.effective_opacity > 0.98,
            "bounced card should settle to full opacity, got {}",
            card_style.effective_opacity
        );
    }

    let recreated_images = *image_creates.lock().unwrap();
    let identical_tab_bounces = *card_bounce_starts.lock().unwrap();
    let horizontal_slides = *card_horizontal_slides.lock().unwrap();
    assert_eq!(
        recreated_images, 0,
        "switching between tabs with identical video lists must not remount/duplicate video cover images (got {recreated_images} image creations)"
    );
    assert_eq!(
        horizontal_slides, 0,
        "video cards must bounce in place with zero horizontal translation (got {horizontal_slides})"
    );
    assert_eq!(
        identical_tab_bounces, 4,
        "switching 2 times across 2 identical video cards should play 4 in-place card bounces (got {identical_tab_bounces})"
    );

    // In-tab search filtering must NOT replay the page-switch card bounce.
    *card_bounce_starts.lock().unwrap() = 0;
    app.type_text("id:search-video", "01")
        .expect("type in-tab search");
    app.wait_for_gone("text:02-color-chapters-demo", nsh_testing::WAIT)
        .expect("filtered out second video");
    app.press("id:clear-search").expect("clear search");
    app.wait_for("text:02-color-chapters-demo")
        .expect("restored second video");
    let in_tab_bounces = *card_bounce_starts.lock().unwrap();
    assert_eq!(
        in_tab_bounces, 0,
        "in-tab search filtering must not replay page-switch card bounce (got {in_tab_bounces})"
    );

    // Switching to 收藏 (empty, different content) and back to 视频库 crossfades in place + bounces cards.
    *card_bounce_starts.lock().unwrap() = 0;
    app.press("text:收藏").expect("switch to empty favorites");
    app.wait_for("text:收藏你想重温的片刻")
        .expect("empty favorites shown");
    app.wait_for_gone("text:01-seek-preview-demo", nsh_testing::WAIT)
        .expect("outgoing cards unmounted when switching to empty favorites");

    app.press("text:视频库").expect("return to library from favorites");
    app.wait_for("text:01-seek-preview-demo")
        .expect("cards restored on library");
    app.wait_for_gone("text:收藏你想重温的片刻", nsh_testing::WAIT)
        .expect("outgoing empty favorites unmounted");
    app.wait(Duration::from_millis(360))
        .expect("settle mount bounce from favorites");
    assert_eq!(
        *card_bounce_starts.lock().unwrap(),
        2,
        "returning from empty favorites to 2 cards should play in-place bounce on both cards"
    );

    // Returning from Settings domain restores the kept-alive Library in place:
    // outer depth push animates cleanly with zero cover image remounts and no
    // repeated per-card bounce wave.
    app.press("text:设置").expect("open settings");
    app.wait_for("text:媒体库位置").expect("settings shown");
    app.wait(Duration::from_millis(320))
        .expect("let library finish hiding past DEPTH_UNMOUNT_MS");
    *image_creates.lock().unwrap() = 0;
    *card_bounce_starts.lock().unwrap() = 0;
    app.press("text:视频库").expect("return to library from settings");
    app.wait_for("text:01-seek-preview-demo")
        .expect("library cards restored from settings");
    app.wait(Duration::from_millis(360))
        .expect("settle depth return from settings");
    assert_eq!(
        *image_creates.lock().unwrap(),
        0,
        "returning from Settings to kept-alive library must not recreate cover images"
    );
    assert_eq!(
        *card_bounce_starts.lock().unwrap(),
        0,
        "returning from Settings to kept-alive library must not replay per-card bounce"
    );
    let restored_style = app
        .screen()
        .view_style("text:01-seek-preview-demo")
        .expect("read restored card style")
        .expect("restored card present");
    assert!(
        restored_style.effective_opacity > 0.98,
        "cards returning from Settings should settle to full opacity, got {}",
        restored_style.effective_opacity
    );

    set_test_config(None);
}

#[test]
fn manage_mode_and_card_delete_respect_playing_protection_and_confirm_batch() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("tempdir");

    // Create 4 real files on disk so we can assert removal never touches local disk files.
    let mut files = Vec::new();
    let mut items = Vec::new();
    let now = Utc::now();
    for (idx, title) in ["星际穿越", "千与千寻", "银翼杀手", "盗梦空间"].iter().enumerate() {
        let p = dir.path().join(format!("{title}.mp4"));
        fs::write(&p, b"fake video bytes").expect("write dummy video");
        let path_str = p.to_string_lossy().into_owned();
        files.push(p);
        items.push(Media {
            path: path_str,
            title: (*title).into(),
            size: (idx as i64 + 1) * 10_000_000,
            modified: now,
            position: 0.0,
            duration: 120.0,
            last_played: None,
            favorite: idx == 0,
        });
    }

    let mut lib = Library::load(dir.path().join("library.json")).expect("load empty");
    lib.items = items;
    lib.save().expect("seed library");

    let mut app = start_headless(LaunchConfig {
        data_dir: dir.path().to_path_buf(),
        intent: LaunchIntent::OpenHub,
        silent: true,
        enable_mpv: false,
    });

    app.wait_for("text:4 个本地视频").expect("seeded library");

    // 1. Header ordering: [search] < [管理] < [添加文件夹] < [打开视频] on the same row.
    let search_x = app
        .screen()
        .layout("id:search-video")
        .expect("search layout")
        .expect("search present")
        .bounds
        .origin
        .x
        .0;
    let manage_bounds = app
        .screen()
        .layout("id:manage-videos-btn")
        .expect("manage layout")
        .expect("manage present")
        .bounds;
    let folder_x = app
        .screen()
        .layout("id:add-folder-btn")
        .expect("folder layout")
        .expect("folder present")
        .bounds
        .origin
        .x
        .0;
    assert!(
        search_x < manage_bounds.origin.x.0 && manage_bounds.origin.x.0 < folder_x,
        "管理 should sit between search ({search_x}) and add-folder ({folder_x}), got {}",
        manage_bounds.origin.x.0
    );
    assert!(
        (manage_bounds.size.height.0 - 32.0).abs() < 1.0,
        "管理 button should be 32px tall, got {}",
        manage_bounds.size.height.0
    );

    // 2. Card delete button sits to the right of 加入队列 on the same row.
    let queue_bounds = app
        .screen()
        .layout("label:加入队列 盗梦空间")
        .expect("queue btn layout")
        .expect("queue btn present")
        .bounds;
    let del_bounds = app
        .screen()
        .layout("label:删除 盗梦空间")
        .expect("delete btn layout")
        .expect("delete btn present")
        .bounds;
    assert!(
        del_bounds.origin.x.0 > queue_bounds.origin.x.0
            && (del_bounds.origin.y.0 - queue_bounds.origin.y.0).abs() < 1.0,
        "card delete button should sit immediately to the right of 加入队列"
    );

    // 3. Single-card delete removes immediately from library without deleting local file.
    app.press("label:删除 盗梦空间").expect("delete single card");
    app.wait_for_gone("label:播放 盗梦空间", nsh_testing::WAIT)
        .expect("deleted card removed");
    app.wait_for("text:3 个本地视频")
        .expect("count decremented to 3");
    app.wait_for("text:已从媒体库移除")
        .expect("single delete toast shown");
    assert!(files[3].exists(), "local disk file must remain intact");

    // 4. Enter manage mode, click two individual cards to select, and batch enqueue them.
    app.press("id:manage-videos-btn").expect("enter manage mode");
    app.wait_for("id:manage-select-all-btn")
        .expect("manage bar shown");
    app.wait_for("text:已选 0 项").expect("zero selected initially");
    app.press("label:选择 千与千寻").expect("select card 1");
    app.press("label:选择 银翼杀手").expect("select card 2");
    app.wait_for("text:已选 2 项").expect("2 items selected via cards");
    app.press("id:manage-enqueue-btn").expect("batch enqueue");
    app.wait_for("id:manage-videos-btn")
        .expect("manage mode exits after batch enqueue");
    app.wait_for("text:已将 2 个视频加入播放队列")
        .expect("batch enqueue toast");

    // 5. Start playing 星际穿越: Space toggles playback and triggers the button press animation.
    app.press("播放 星际穿越").expect("play interstellar");
    app.wait_for("label:播放队列").expect("entered player");
    app.wait_for("label:暂停").expect("transport pause button shown");

    let space_recording = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let space_scale_anims = std::sync::Arc::new(Mutex::new(0usize));
    let rec_flag = std::sync::Arc::clone(&space_recording);
    let scale_cnt = std::sync::Arc::clone(&space_scale_anims);
    app.observe(move |_step, batch| {
        if !rec_flag.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        for item in &batch.items {
            if matches!(
                item,
                nsh_core::MountItem::Animation(
                    nsh_core::animation::AnimationOp::Start { .. }
                        | nsh_core::animation::AnimationOp::StartComposite { .. }
                )
            ) {
                *scale_cnt.lock().unwrap() += 1;
            }
        }
    });

    space_recording.store(true, std::sync::atomic::Ordering::Relaxed);
    app.press_key("space").expect("press space to pause");
    app.wait_for("label:播放").expect("space paused playback");
    space_recording.store(false, std::sync::atomic::Ordering::Relaxed);
    assert!(
        *space_scale_anims.lock().unwrap() >= 1,
        "pressing Space must trigger the Play/Pause button press motion animation"
    );
    let settled_style = app
        .screen()
        .view_style("label:播放")
        .expect("read settled play button style")
        .expect("play button still present");
    assert!(
        settled_style
            .background_color
            .is_none_or(|c| (c & 0xff) == 0),
        "play button background should return to transparent after press flash, got {:?}",
        settled_style.background_color
    );
    app.press("返回媒体库").expect("back to library");
    app.wait_for("text:3 个本地视频").expect("back in library");
    assert!(
        app.press("label:删除 星际穿越").is_err(),
        "currently playing video delete button must be disabled"
    );
    assert!(app.shows("星际穿越"), "playing video remains in library");

    // 6. Re-enter manage mode -> 全选 excludes the currently playing video (selects 2 of 3).
    app.press("id:manage-videos-btn")
        .expect("re-enter manage mode");
    app.wait_for("id:manage-select-all-btn")
        .expect("manage bar shown again");
    app.press("id:manage-select-all-btn")
        .expect("select all selectable");
    app.wait_for("text:已选 2 项")
        .expect("select-all excludes currently playing video");
    assert!(app.shows("取消全选"), "select-all label toggles to 取消全选");

    // Click 移除 -> cancel confirm keeps items -> confirm removes them.
    app.press("id:manage-remove-btn")
        .expect("open batch remove confirm");
    app.wait_for("text:从媒体库移除 2 个视频？")
        .expect("confirm dialog shown");
    app.press("text:取消").expect("cancel batch remove");
    app.wait_for_gone("text:从媒体库移除 2 个视频？", nsh_testing::WAIT)
        .expect("confirm dialog closed");
    assert!(app.shows("千与千寻") && app.shows("银翼杀手"));

    // Confirm batch remove this time.
    app.press("id:manage-remove-btn")
        .expect("re-open batch remove confirm");
    app.wait_for("text:确认移除").expect("confirm action visible");
    app.press("text:确认移除").expect("confirm batch remove");
    app.wait_for_gone("label:播放 千与千寻", nsh_testing::WAIT)
        .expect("selected item 1 removed");
    app.wait_for_gone("label:播放 银翼杀手", nsh_testing::WAIT)
        .expect("selected item 2 removed");
    app.wait_for("text:1 个本地视频")
        .expect("only playing video remains in library");
    app.wait_for("id:manage-videos-btn")
        .expect("exited manage mode after batch remove");

    // 7. Close playback via the mini-player × button -> mini-player collapses and
    //    the previously playing video can now be removed.
    app.wait_for("id:mini-player-close")
        .expect("mini-player close button visible");
    app.press("id:mini-player-close")
        .expect("close playback from mini-player");
    app.wait_for_gone("id:mini-player-close", nsh_testing::WAIT)
        .expect("mini-player collapsed after stopping playback");
    app.wait_for_gone("label:返回正在播放", nsh_testing::WAIT)
        .expect("mini-player body unmounted");

    // All local disk files remain untouched; library.json persisted only 星际穿越.
    for path in &files {
        assert!(path.exists(), "local file {} must never be deleted", path.display());
    }
    let reloaded = Library::load(dir.path().join("library.json")).expect("reload library");
    assert_eq!(reloaded.items.len(), 1);
    assert_eq!(reloaded.items[0].title, "星际穿越");

    set_test_config(None);
}

#[test]
fn seek_bar_drag_and_release_does_not_flicker_or_bounce_back() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("tempdir");
    let video = dir.path().join("seek-drag.mkv");
    let video_str = video.to_str().expect("utf8");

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
            video_str,
        ])
        .output()
        .expect("ffmpeg must be installed");
    assert!(
        out.status.success(),
        "ffmpeg failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let lib_path = dir.path().join("library.json");
    let mut lib = Library::load(&lib_path).expect("load empty");
    lib.merge(vec![Media {
        path: video_str.to_owned(),
        title: "拖动不闪烁".into(),
        size: fs::metadata(&video).expect("meta").len() as i64,
        modified: Utc::now(),
        position: 0.0,
        duration: 6.0,
        last_played: None,
        favorite: false,
    }]);
    lib.save().expect("seed library.json");

    let mut app = start_headless(LaunchConfig {
        data_dir: dir.path().to_path_buf(),
        intent: LaunchIntent::OpenHub,
        silent: true,
        enable_mpv: true,
    });

    app.wait_for("text:1 个本地视频").expect("library count");
    app.press("播放 拖动不闪烁").expect("play test video");
    app.wait_for("text:00:06").expect("video loaded with duration");

    let bar_layout = app
        .screen()
        .layout("id:seek-bar")
        .expect("query seek-bar layout")
        .expect("seek-bar laid out");
    let rail_len = (bar_layout.bounds.size.width.0 - 14.0).max(100.0);
    let drag_dx = rail_len * (4.0 / 6.0);

    app.drag_and_hold(
        "label:播放进度",
        point(px(drag_dx), px(0.0)),
        DragOptions::default(),
    )
    .expect("drag and hold seek thumb");

    // Hold across multiple 80ms tick() cycles: UI readout stays at scrubbed time
    // and bridge does not spam seeks mid-drag.
    for _ in 0..7 {
        app.wait(Duration::from_millis(40)).expect("pump hold frame");
        assert!(
            !app.shows("00:00") && !app.shows("00:01"),
            "seek bar bounced back during drag hold"
        );
        let bridge_pos = active_bridge()
            .expect("active bridge")
            .snapshot()
            .state
            .position;
        assert!(
            bridge_pos < 2.5,
            "drag mid-hold should not commit mpv seek early, got {bridge_pos}"
        );
    }

    app.drop_held().expect("release seek thumb");

    for _ in 0..15 {
        app.wait(Duration::from_millis(30))
            .expect("pump post-release frame");
        assert!(
            !app.shows("00:00") && !app.shows("00:01") && !app.shows("00:02"),
            "seek bar flickered back after drag release"
        );
        let snap = active_bridge().expect("active bridge").snapshot();
        assert!(
            snap.state.position >= 3.0,
            "bridge position bounced back after release: {} (seeking={})",
            snap.state.position,
            snap.state.seeking
        );
    }

    let final_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < final_deadline {
        let snap = active_bridge().expect("active bridge").snapshot();
        assert!(
            snap.state.position >= 3.0,
            "bridge position bounced back while settling: {}",
            snap.state.position
        );
        if !snap.state.seeking {
            assert!(
                snap.state.position >= 3.25,
                "unexpected settled position after drag: {}",
                snap.state.position
            );
            break;
        }
        app.wait(Duration::from_millis(25)).expect("wait settle");
    }

    if let Some(bridge) = active_bridge() {
        bridge.shutdown();
    }
    set_test_config(None);
}

const EMPTY_FOLDERS_CAPTION: &str = "尚未添加媒体库位置。点击「添加文件夹」开始管理你的视频目录。";

fn empty_launch(dir: &std::path::Path) -> LaunchConfig {
    LaunchConfig {
        data_dir: dir.to_path_buf(),
        intent: LaunchIntent::OpenHub,
        silent: true,
        enable_mpv: false,
    }
}

/// Pumps frames until `path` exists and its contents contain `needle`.
fn wait_for_file_contains(app: &mut Headless, path: &std::path::Path, needle: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if fs::read_to_string(path).is_ok_and(|raw| raw.contains(needle)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{} never contained {needle}; last content: {:?}",
            path.display(),
            fs::read_to_string(path).ok()
        );
        app.wait(Duration::from_millis(40)).expect("pump frame");
    }
}

#[test]
fn settings_four_sections_and_shortcuts_moved() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("tempdir");
    let mut app = start_headless(empty_launch(dir.path()));

    app.wait_for("text:这里，还缺一部好片。")
        .expect("empty library state");
    app.press("text:设置").expect("navigate settings");

    // 基础 (default): library locations + screenshot capture, no shortcuts.
    app.wait_for("text:媒体库位置").expect("basic tab shown");
    assert!(app.shows("截图 / 帧捕获"));
    assert!(app.shows(EMPTY_FOLDERS_CAPTION));
    assert!(app.screen().matches("id:settings-add-folder").unwrap());
    assert!(app.screen().matches("id:settings-rescan-folders").unwrap());
    assert!(app.screen().matches("id:settings-change-screenshot-dir").unwrap());
    assert!(app.screen().matches("id:settings-reset-screenshot-dir").unwrap());
    assert!(app.screen().matches("id:settings-screenshot-ask-toggle").unwrap());
    assert!(!app.shows("键盘快捷键"));
    assert!(!app.shows("应用主题"));
    assert!(!app.shows("播放与隐私"));

    // 外观
    app.press("id:settings-tab-appearance")
        .expect("open appearance tab");
    app.wait_for("text:应用主题").expect("appearance panel");
    assert!(app.screen().matches("id:settings-theme-system").unwrap());
    assert!(app.screen().matches("id:settings-theme-dark").unwrap());
    assert!(app.screen().matches("id:settings-theme-light").unwrap());
    assert!(app.shows("跟随系统"));
    assert!(app.shows("深色"));
    assert!(app.shows("浅色"));
    assert!(!app.shows("媒体库位置"));

    // 快捷键: includes the new screenshot shortcut.
    app.press("id:settings-tab-shortcuts")
        .expect("open shortcuts tab");
    app.wait_for("text:键盘快捷键").expect("shortcuts panel");
    assert!(app.shows("视频截图"));
    assert!(app.shows("退出全屏 / 返回视频库"));
    assert!(!app.shows("应用主题"));

    // 高级
    app.press("id:settings-tab-advanced")
        .expect("open advanced tab");
    app.wait_for("text:播放与隐私").expect("advanced panel");
    assert!(app.shows("维护与重置"));
    assert!(app.screen().matches("id:settings-clear-thumbs").unwrap());
    assert!(app.screen().matches("id:settings-reset-settings").unwrap());
    assert!(!app.shows("键盘快捷键"));

    // Back to 基础.
    app.press("id:settings-tab-basic").expect("back to basic tab");
    app.wait_for("text:媒体库位置").expect("basic tab again");

    set_test_config(None);
}

#[test]
fn settings_theme_switch_persists_and_adapts() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("tempdir");
    let settings_file = dir.path().join("settings.json");
    let mut app = start_headless(empty_launch(dir.path()));

    app.wait_for("text:这里，还缺一部好片。")
        .expect("empty library state");
    app.press("text:设置").expect("navigate settings");
    app.wait_for("text:媒体库位置").expect("settings shown");
    app.press("id:settings-tab-appearance")
        .expect("open appearance tab");
    app.wait_for("text:应用主题").expect("appearance panel");
    assert!(app.shows("深黑 #050608 舞台"));
    assert!(app.shows("冷白 #F8F9FB 舞台"));
    assert!(app.shows("同步 Omarchy 深浅"));

    app.press("id:settings-theme-light").expect("select light");
    wait_for_file_contains(&mut app, &settings_file, r#""theme": "light""#);
    app.wait(Duration::from_millis(200))
        .expect("settle light theme");
    assert!(
        app.screen().matches("id:settings-theme-light").unwrap(),
        "theme cards stay mounted after switching to light"
    );
    assert!(app.shows("应用主题"));

    app.press("id:settings-theme-system").expect("select system");
    wait_for_file_contains(&mut app, &settings_file, r#""theme": "system""#);

    app.press("id:settings-theme-dark").expect("select dark");
    wait_for_file_contains(&mut app, &settings_file, r#""theme": "dark""#);
    assert!(app.shows("应用主题"));

    set_test_config(None);
}

#[test]
fn settings_screenshot_toggle_and_reset_defaults() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("tempdir");
    let settings_file = dir.path().join("settings.json");
    let mut app = start_headless(empty_launch(dir.path()));

    app.wait_for("text:这里，还缺一部好片。")
        .expect("empty library state");
    app.press("text:设置").expect("navigate settings");
    app.wait_for("text:截图 / 帧捕获")
        .expect("screenshot panel shown");
    assert!(
        app.shows("默认"),
        "default screenshot directory shows the 默认 badge"
    );

    app.press("id:settings-screenshot-ask-toggle")
        .expect("toggle ask-every-time on");
    wait_for_file_contains(
        &mut app,
        &settings_file,
        r#""screenshot_ask_every_time": true"#,
    );

    app.press("id:settings-tab-appearance")
        .expect("open appearance tab");
    app.wait_for("text:应用主题").expect("appearance panel");
    app.press("id:settings-theme-light").expect("select light");
    wait_for_file_contains(&mut app, &settings_file, r#""theme": "light""#);

    app.press("id:settings-tab-advanced")
        .expect("open advanced tab");
    app.wait_for("text:维护与重置").expect("maintenance panel");
    app.press("id:settings-reset-settings")
        .expect("reset settings to defaults");
    wait_for_file_contains(&mut app, &settings_file, r#""theme": "dark""#);
    wait_for_file_contains(
        &mut app,
        &settings_file,
        r#""screenshot_ask_every_time": false"#,
    );

    let reloaded = AppSettings::load(&settings_file).expect("reload settings");
    assert!(reloaded.library_folders.is_empty());
    assert!(!reloaded.screenshot_ask_every_time);
    assert!(!reloaded.is_custom_screenshot_dir());

    set_test_config(None);
}

#[test]
fn settings_library_folders_startup_scan_and_remove() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("data dir");
    let media_dir = tempfile::tempdir().expect("media dir");

    let folder_video = media_dir.path().join("folder-clip.mp4");
    fs::write(&folder_video, b"folder video").expect("folder video");
    let standalone = dir.path().join("standalone.mp4");
    fs::write(&standalone, b"standalone video").expect("standalone video");
    let standalone_str = standalone.to_string_lossy().into_owned();

    let lib_path = dir.path().join("library.json");
    let mut lib = Library::load(&lib_path).expect("load empty library");
    lib.merge(vec![Media {
        path: standalone_str.clone(),
        title: "standalone".into(),
        size: 16,
        modified: Utc::now(),
        position: 0.0,
        duration: 0.0,
        last_played: None,
        favorite: false,
    }]);
    lib.save().expect("seed library.json");

    let settings_file = dir.path().join("settings.json");
    let mut settings = AppSettings::load(&settings_file).expect("load settings");
    let (_canonical, added) = settings
        .add_library_folder(media_dir.path())
        .expect("add library folder");
    assert!(added);
    settings.save().expect("seed settings.json");

    let mut app = start_headless(empty_launch(dir.path()));

    // Startup auto-scan discovers the configured folder's video.
    app.wait_for("text:2 个本地视频")
        .expect("startup scan imported folder video");

    app.press("text:设置").expect("navigate settings");
    app.wait_for("text:媒体库位置").expect("basic tab shown");
    assert!(
        app.screen()
            .matches("id:settings-remove-folder-0")
            .unwrap(),
        "configured folder row with remove button is listed"
    );
    assert!(!app.shows(EMPTY_FOLDERS_CAPTION));

    app.press("id:settings-remove-folder-0")
        .expect("remove library folder");
    app.wait_for("text:1 个本地视频")
        .expect("folder video removed from library");
    app.wait_for(&format!("text:{EMPTY_FOLDERS_CAPTION}"))
        .expect("empty folder list shown after removal");

    let reloaded = Library::load(&lib_path).expect("reload library");
    assert_eq!(reloaded.items.len(), 1);
    assert_eq!(reloaded.items[0].path, standalone_str);
    assert!(folder_video.exists(), "disk file must remain untouched");
    assert!(standalone.exists(), "standalone file must remain untouched");
    let reloaded_settings = AppSettings::load(&settings_file).expect("reload settings");
    assert!(reloaded_settings.library_folders.is_empty());

    set_test_config(None);
}

#[test]
fn large_library_settings_roundtrip_preserves_scroll_syncs_mutations_and_stays_fast() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };

    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("tempdir");
    let folder_dir = tempfile::tempdir().expect("folder tempdir");
    let folder_video = folder_dir.path().join("folder-clip.mp4");
    fs::write(&folder_video, b"folder video").expect("write folder video");

    let thumb_dir = dir.path().join("thumbnails");
    fs::create_dir_all(&thumb_dir).expect("create thumbs dir");

    let lib_path = dir.path().join("library.json");
    let mut lib = Library::load(&lib_path).expect("load empty library");
    let now = Utc::now();
    for i in 0..500usize {
        let p = dir.path().join(format!("clip-{i:04}.mp4"));
        let item = Media {
            path: p.to_string_lossy().into_owned(),
            title: format!("Large Clip {i:04}"),
            size: 100_000_000 + i as i64 * 1024,
            modified: now - chrono::Duration::seconds(i as i64),
            position: 0.0,
            duration: 180.0,
            last_played: None,
            favorite: i % 10 == 0,
        };
        let key = vetra::library::thumbnail_key(&item);
        fs::write(thumb_dir.join(format!("{key}.jpg")), b"\xff\xd8\xff\xd9")
            .expect("seed dummy thumb");
        lib.items.push(item);
    }
    lib.save().expect("seed 500-item library");

    let settings_file = dir.path().join("settings.json");
    let mut settings = AppSettings::load(&settings_file).expect("load settings");
    let (_canon, added) = settings
        .add_library_folder(folder_dir.path())
        .expect("add library folder");
    assert!(added);
    settings.save().expect("seed settings");

    let mut app = start_headless(empty_launch(dir.path()));
    app.wait_for("text:501 个本地视频")
        .expect("500 seeded + 1 folder video loaded");
    app.set_viewport(size(px(1240.0), px(720.0)))
        .expect("set viewport");

    // 1. Virtualization sanity: leading cards are mounted while far-offscreen cards are not.
    assert!(
        app.shows("Large Clip 0000"),
        "leading virtualized card should be visible"
    );
    assert!(
        !app.shows("Large Clip 0499"),
        "far-offscreen card 0499 must not be mounted upfront in virtual_list"
    );

    // 2. Scroll down so back-to-top appears and leading clip scrolls out of view.
    app.scroll("id:library-scroll", px(900.0))
        .expect("scroll 500-item library down");
    app.wait_for("id:back-to-top")
        .expect("back-to-top visible after scrolling down");

    let recording = Arc::new(AtomicBool::new(false));
    let image_creates = Arc::new(Mutex::new(0usize));
    let total_creates = Arc::new(Mutex::new(0usize));
    let rec_cb = Arc::clone(&recording);
    let img_cb = Arc::clone(&image_creates);
    let tot_cb = Arc::clone(&total_creates);
    app.observe(move |_step, batch| {
        if !rec_cb.load(Ordering::Relaxed) {
            return;
        }
        for item in &batch.items {
            if let nsh_core::MountItem::Create { kind, .. } = item {
                *tot_cb.lock().unwrap() += 1;
                if matches!(kind, nsh_core::ViewKind::Image) {
                    *img_cb.lock().unwrap() += 1;
                }
            }
        }
    });

    // 3. Switch to Settings, let Library finish hiding (> 240ms), then return warm.
    app.press("text:设置").expect("open settings");
    app.wait_for("text:媒体库位置").expect("settings visible");
    app.wait(Duration::from_millis(320))
        .expect("wait for keep-alive library to hide");

    *image_creates.lock().unwrap() = 0;
    *total_creates.lock().unwrap() = 0;
    recording.store(true, Ordering::Relaxed);
    app.press("text:视频库").expect("return to 501-item library");
    recording.store(false, Ordering::Relaxed);

    app.wait_for("id:library-header")
        .expect("library restored");
    app.wait(Duration::from_millis(320))
        .expect("settle return depth push");

    let recreated_images = *image_creates.lock().unwrap();
    let recreated_views = *total_creates.lock().unwrap();
    assert_eq!(
        recreated_images, 0,
        "warm return from Settings must not recreate virtualized cover images"
    );
    assert!(
        recreated_views < 60,
        "warm return from Settings into a 501-video library must stay O(1) (got {recreated_views} created views)"
    );
    assert!(
        app.screen().matches("id:back-to-top").unwrap(),
        "returning from Settings must preserve the user's scrolled position"
    );

    // 4. Re-clicking Settings while on Settings must NOT reset the hidden Library's scroll position.
    app.press("text:设置").expect("open settings again");
    app.wait_for("text:媒体库位置").expect("settings shown");
    app.press("text:设置").expect("re-click active settings");

    // 5. Mutate folder list, theme, and thumbnail cache from Settings while Library stays kept alive.
    app.press("id:settings-remove-folder-0")
        .expect("remove configured folder");
    app.wait_for("text:500 个本地视频")
        .expect("sidebar reflects removed folder");

    app.press("id:settings-tab-appearance")
        .expect("open appearance tab");
    app.press("text:浅色").expect("switch to light theme");
    wait_for_file_contains(&mut app, &settings_file, "\"theme\": \"light\"");

    app.press("id:settings-tab-advanced")
        .expect("open advanced tab");
    app.press("id:settings-clear-thumbs")
        .expect("clear thumbnail cache");
    app.wait_for("text:已清理缩略图缓存")
        .expect("cache cleared toast");
    let remaining_thumbs = fs::read_dir(&thumb_dir)
        .expect("read thumbs dir")
        .filter_map(Result::ok)
        .count();
    assert_eq!(remaining_thumbs, 0, "disk thumbnail cache should be empty");

    // 6. Return to Library and verify all mutations synced cleanly with zero stale state.
    app.press("text:视频库")
        .expect("return to library after settings mutations");
    app.wait_for("text:全部视频").expect("library visible");
    app.wait(Duration::from_millis(320))
        .expect("settle return after mutations");
    assert!(app.shows("500 个本地视频"));
    assert!(
        app.screen().matches("id:back-to-top").unwrap(),
        "scroll position remains preserved across Settings mutations and Settings re-click"
    );

    set_test_config(None);
}

#[test]
fn now_playing_full_bleed_overlay_header_without_subtitle_and_compact_transport() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("tempdir");
    let video = dir.path().join("full-bleed.mkv");
    let video_str = video.to_str().expect("utf8");

    let out = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24",
            "-t",
            "3",
            "-c:v",
            "mpeg4",
            "-threads",
            "1",
            video_str,
        ])
        .output()
        .expect("ffmpeg must be installed");
    assert!(
        out.status.success(),
        "ffmpeg failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let lib_path = dir.path().join("library.json");
    let mut lib = Library::load(&lib_path).expect("load empty");
    lib.merge(vec![Media {
        path: video_str.to_owned(),
        title: "无黑边测试视频".into(),
        size: fs::metadata(&video).expect("meta").len() as i64,
        modified: Utc::now(),
        position: 0.0,
        duration: 3.0,
        last_played: None,
        favorite: false,
    }]);
    lib.save().expect("seed library.json");

    let mut app = start_headless(LaunchConfig {
        data_dir: dir.path().to_path_buf(),
        intent: LaunchIntent::OpenHub,
        silent: true,
        enable_mpv: true,
    });

    app.wait_for("text:1 个本地视频").expect("library count");
    app.press("播放 无黑边测试视频").expect("play test video");
    app.wait_for("text:00:03").expect("video loaded");
    app.wait(Duration::from_millis(320))
        .expect("settle now playing depth transition");

    assert!(app.shows("无黑边测试视频"));
    assert!(!app.shows("本地播放"));
    assert!(!app.shows("320 × 180"));
    assert!(!app.shows("mpeg4"));

    let stage = app
        .screen()
        .layout("id:player-video-stage")
        .expect("query video stage layout")
        .expect("video stage laid out");
    let header = app
        .screen()
        .layout("id:player-header")
        .expect("query player header layout")
        .expect("player header laid out");
    let transport = app
        .screen()
        .layout("id:player-transport-bar")
        .expect("query transport bar layout")
        .expect("transport bar laid out");

    let stage_top = stage.bounds.origin.y.0;
    let stage_bottom = stage_top + stage.bounds.size.height.0;
    let header_top = header.bounds.origin.y.0;
    let transport_bottom = transport.bounds.origin.y.0 + transport.bounds.size.height.0;

    assert!(
        stage_top <= header_top + 1.0,
        "video stage top ({stage_top}) must cover player header top ({header_top})"
    );
    assert!(
        stage_bottom >= transport_bottom - 1.0,
        "video stage bottom ({stage_bottom}) must cover transport bar bottom ({transport_bottom})"
    );

    let seek_bar = app
        .screen()
        .layout("id:seek-bar")
        .expect("query seek-bar layout")
        .expect("seek-bar laid out");
    let play_btn = app
        .screen()
        .layout("label:暂停")
        .expect("query pause button layout")
        .or_else(|| {
            app.screen()
                .layout("label:播放")
                .expect("query play button layout")
        })
        .expect("play/pause button laid out");

    let seek_bottom = seek_bar.bounds.origin.y.0 + seek_bar.bounds.size.height.0;
    let play_top = play_btn.bounds.origin.y.0;
    let vertical_gap = play_top - seek_bottom;
    assert!(
        (0.0..=8.0).contains(&vertical_gap),
        "seek bar to play/pause vertical gap should be compact (0..=8 pts), got {vertical_gap}"
    );

    if let Some(bridge) = active_bridge() {
        bridge.shutdown();
    }
    set_test_config(None);
}

fn generate_test_video(path: &std::path::Path, seconds: u32) {
    let path_str = path.to_str().expect("utf8 path");
    let dur = seconds.to_string();
    let out = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24",
            "-t",
            &dur,
            "-c:v",
            "mpeg4",
            "-threads",
            "1",
            path_str,
        ])
        .output()
        .expect("ffmpeg must be installed");
    assert!(
        out.status.success(),
        "ffmpeg failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn file_launch_opens_focused_player_without_sidebar_or_library_mutation() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let data_dir = tempfile::tempdir().expect("data dir");
    let ext_dir = tempfile::tempdir().expect("ext dir");

    let lib_path = data_dir.path().join("library.json");
    let lib_video = data_dir.path().join("图书馆旧片.mp4");
    fs::write(&lib_video, b"seeded").expect("write seeded video");
    let mut lib = Library::load(&lib_path).expect("load empty library");
    lib.merge(vec![Media {
        path: lib_video.to_string_lossy().into_owned(),
        title: "图书馆旧片".into(),
        size: 1_000_000,
        modified: Utc::now(),
        position: 12.0,
        duration: 120.0,
        last_played: None,
        favorite: false,
    }]);
    lib.save().expect("seed library.json");
    let initial_library_bytes = fs::read(&lib_path).expect("read initial library.json");

    let ext_video = ext_dir.path().join("外部测试片.mkv");
    generate_test_video(&ext_video, 3);

    let mut app = start_headless(LaunchConfig {
        data_dir: data_dir.path().to_path_buf(),
        intent: LaunchIntent::PlayTargets {
            targets: NonEmptyPaths {
                first: ext_video.clone(),
                rest: Vec::new(),
            },
            subtitles: Vec::new(),
        },
        silent: true,
        enable_mpv: true,
    });

    app.wait_for("id:player-video-stage")
        .expect("focused player stage shown immediately");
    app.wait_for("text:外部测试片")
        .expect("external video title shown");
    app.wait_for("text:00:03")
        .expect("external video loaded and playing in libmpv");

    assert!(
        app.screen().matches("id:focused-open-library").unwrap(),
        "focused player header must offer 打开媒体库 button"
    );
    assert!(app.screen().matches("label:最小化").unwrap());
    assert!(app.screen().matches("label:最大化").unwrap());
    assert!(app.screen().matches("label:关闭窗口").unwrap());

    assert!(
        !app.screen().matches("label:主导航").unwrap(),
        "sidebar must not be mounted in FocusedPlayer"
    );
    assert!(!app.shows("视频库"));
    assert!(!app.shows("图书馆旧片"));
    assert!(!app.shows("正在导入…"));

    let after_library_bytes = fs::read(&lib_path).expect("read library.json after playback");
    assert_eq!(
        after_library_bytes, initial_library_bytes,
        "FocusedPlayer must never overwrite or pollute library.json"
    );

    if let Some(bridge) = active_bridge() {
        bridge.shutdown();
    }
    set_test_config(None);
}

#[test]
fn focused_player_enter_hub_lazily_loads_library_and_keeps_mini_player() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let data_dir = tempfile::tempdir().expect("data dir");
    let folder_dir = tempfile::tempdir().expect("folder dir");
    let ext_dir = tempfile::tempdir().expect("ext dir");

    let seeded_video = data_dir.path().join("馆藏影片.mp4");
    fs::write(&seeded_video, b"seeded").expect("write seeded");
    let lib_path = data_dir.path().join("library.json");
    let mut lib = Library::load(&lib_path).expect("load empty");
    lib.merge(vec![Media {
        path: seeded_video.to_string_lossy().into_owned(),
        title: "馆藏影片".into(),
        size: 2_000_000,
        modified: Utc::now(),
        position: 0.0,
        duration: 90.0,
        last_played: None,
        favorite: false,
    }]);
    lib.save().expect("save library");
    let initial_library_bytes = fs::read(&lib_path).expect("read initial library");

    let folder_video = folder_dir.path().join("目录新片.mp4");
    fs::write(&folder_video, b"folder clip").expect("write folder clip");
    let settings_path = data_dir.path().join("settings.json");
    let mut settings = AppSettings::load(&settings_path).expect("load settings");
    settings
        .add_library_folder(folder_dir.path())
        .expect("add folder");
    settings.save().expect("save settings");

    let ext_video = ext_dir.path().join("直开影片.mkv");
    generate_test_video(&ext_video, 3);

    let mut app = start_headless(LaunchConfig {
        data_dir: data_dir.path().to_path_buf(),
        intent: LaunchIntent::PlayTargets {
            targets: NonEmptyPaths {
                first: ext_video.clone(),
                rest: Vec::new(),
            },
            subtitles: Vec::new(),
        },
        silent: true,
        enable_mpv: true,
    });

    app.wait_for("id:player-video-stage")
        .expect("focused player shown");
    app.wait_for("text:00:03").expect("external video playing");
    assert!(!app.shows("馆藏影片"));
    assert_eq!(
        fs::read(&lib_path).expect("read library before enter_hub"),
        initial_library_bytes,
        "configured folder rescan must stay deferred while in FocusedPlayer"
    );

    app.press("id:focused-open-library")
        .expect("press 打开媒体库");
    app.wait_for("text:全部视频").expect("hub library visible");
    app.wait_for("text:馆藏影片")
        .expect("seeded library item lazily loaded");
    app.wait_for("text:2 个本地视频")
        .expect("deferred configured folder rescan completed");
    assert!(app.shows("目录新片"));
    assert!(app.screen().matches("label:主导航").unwrap());

    app.wait_for("id:mini-player-open")
        .expect("active external video continues in mini player");
    assert!(app.shows("直开影片"));

    let reloaded = Library::load(&lib_path).expect("reload library after enter_hub");
    assert_eq!(reloaded.items.len(), 2);
    assert!(
        !reloaded.items.iter().any(|m| m.title == "直开影片"),
        "external file must not be added to library.json after entering Hub"
    );

    if let Some(bridge) = active_bridge() {
        bridge.shutdown();
    }
    set_test_config(None);
}

#[test]
fn focused_player_escape_does_not_open_library_and_closes_overlays() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let data_dir = tempfile::tempdir().expect("data dir");
    let ext_dir = tempfile::tempdir().expect("ext dir");
    let ext_video = ext_dir.path().join("单集片.mkv");
    fs::write(&ext_video, b"dummy video").expect("write dummy");

    let mut app = start_headless(LaunchConfig {
        data_dir: data_dir.path().to_path_buf(),
        intent: LaunchIntent::PlayTargets {
            targets: NonEmptyPaths {
                first: ext_video,
                rest: Vec::new(),
            },
            subtitles: Vec::new(),
        },
        silent: true,
        enable_mpv: false,
    });

    app.wait_for("id:player-video-stage")
        .expect("focused player shown");
    app.wait_for("text:单集片").expect("title shown");

    app.press("字幕与音轨").expect("open tracks panel");
    app.wait_for("text:添加外挂字幕").expect("tracks bar shown");
    app.press_key("escape").expect("press esc to close tracks");
    app.wait_for_gone("text:添加外挂字幕", nsh_testing::WAIT)
        .expect("tracks bar closed");
    assert!(app.screen().matches("id:focused-open-library").unwrap());
    assert!(!app.shows("视频库"));

    app.press("label:播放队列").expect("open queue panel");
    app.wait_for("text:浏览媒体库").expect("queue panel shown");
    app.press_key("escape").expect("press esc to close queue");
    app.wait_for_gone("text:浏览媒体库", nsh_testing::WAIT)
        .expect("queue panel closed");
    assert!(app.screen().matches("id:focused-open-library").unwrap());
    assert!(!app.shows("视频库"));

    app.press_key("escape").expect("press esc again");
    app.wait(Duration::from_millis(120)).expect("settle");
    assert!(app.screen().matches("id:focused-open-library").unwrap());
    assert!(!app.screen().matches("label:主导航").unwrap());
    assert!(!app.shows("视频库"));
    assert!(!data_dir.path().join("library.json").exists());

    set_test_config(None);
}

#[test]
fn focused_player_multi_file_and_directory_launch_queues_externally() {
    let _guard = UI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let data_dir = tempfile::tempdir().expect("data dir");
    let media_dir = tempfile::tempdir().expect("media dir");

    fs::write(media_dir.path().join("01-第一集.mkv"), b"ep1").expect("ep1");
    fs::write(media_dir.path().join("02-第二集.mp4"), b"ep2").expect("ep2");
    fs::write(media_dir.path().join("readme.txt"), b"ignore").expect("ignore");

    let mut app = start_headless(LaunchConfig {
        data_dir: data_dir.path().to_path_buf(),
        intent: LaunchIntent::PlayTargets {
            targets: NonEmptyPaths {
                first: media_dir.path().to_path_buf(),
                rest: Vec::new(),
            },
            subtitles: Vec::new(),
        },
        silent: true,
        enable_mpv: false,
    });

    app.wait_for("id:player-video-stage")
        .expect("focused player shown");
    app.wait_for("text:01-第一集")
        .expect("first discovered video playing");
    assert!(!app.screen().matches("label:主导航").unwrap());

    app.press("label:播放队列").expect("open queue panel");
    app.wait_for("text:浏览媒体库").expect("queue panel shown");
    assert!(app.shows("2"), "queue badge should show 2 videos");
    assert!(app.screen().matches("label:播放队列项 01-第一集").unwrap());
    assert!(app.screen().matches("label:播放队列项 02-第二集").unwrap());
    assert!(!app.shows("readme"));

    app.press("label:播放队列项 02-第二集")
        .expect("switch to second video");
    app.wait_for("text:02-第二集")
        .expect("second video active");
    assert!(app.screen().matches("id:focused-open-library").unwrap());
    assert!(!app.screen().matches("label:主导航").unwrap());
    assert!(
        !data_dir.path().join("library.json").exists(),
        "directory launch in FocusedPlayer must never create library.json"
    );

    set_test_config(None);
}
