#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ui;

use gpui_kit::component::Theme;
use gpui_kit::*;

fn main() {
    if std::env::args().any(|arg| arg == "--mock-agent") {
        if let Err(error) = vela_core::run_mock_agent() {
            eprintln!("{error}");
        }
        return;
    }
    let core = match vela_core::home().and_then(vela_core::Core::open) {
        Ok(core) => core,
        Err(error) => {
            eprintln!("Vela 无法启动：{error}");
            return;
        }
    };
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            Theme::update(cx, |theme| {
                theme.font_family = "Microsoft YaHei UI".into();
                theme.mono_font_family = "Cascadia Code".into();
                theme.font_size = px(14.);
                theme.mono_font_size = px(12.5);
                theme.radius = px(8.);
                theme.radius_lg = px(12.);
                theme.background = rgb(0xFFFFFF).into();
                theme.foreground = rgb(0x1F1E1C).into();
                theme.border = rgb(0xE8E6E1).into();
                theme.input = rgb(0xE8E6E1).into();
                theme.muted = rgb(0xF7F7F6).into();
                theme.muted_foreground = rgb(0x6B6862).into();
                theme.title_bar = rgb(0xFAFAF9).into();
                theme.title_bar_border = rgb(0xE8E6E1).into();
            });
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: None,
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                app_owns_titlebar_drag: true,
                window_min_size: Some(Size {
                    width: px(840.),
                    height: px(540.),
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| ui::VelaApp::new(core, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
