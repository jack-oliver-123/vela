#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod desktop;
mod theme;
mod ui;

use gpui_kit::component::Theme;
use gpui_kit::*;

use crate::theme::{radius, rgb, CANVAS, HAIRLINE, INK, SECONDARY, SIDEBAR, TITLEBAR};

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--model-fixture") {
        if vela_core::kernel::run_model_fixture().is_err() {
            std::process::exit(1);
        }
        return;
    }
    if std::env::args().any(|arg| arg == "--mock-agent") {
        if let Err(error) = vela_core::run_mock_agent() {
            eprintln!("{error}");
        }
        return;
    }
    if std::env::args().any(|arg| arg == "--acp-fixture") {
        if let Err(error) = vela_core::run_fixture() {
            eprintln!("{error}");
        }
        return;
    }
    if std::env::args().any(|arg| arg == "--mcp-fixture") {
        if let Err(error) = vela_core::run_mcp_fixture() {
            eprintln!("{error}");
        }
        return;
    }
    if std::env::args().any(|arg| arg == "--doctor-json") {
        match vela_core::home().and_then(vela_core::Core::doctor_report) {
            Ok(report) => println!("{report}"),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        };
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--wsl-doctor") {
        let result = vela_core::bridge::distributions().and_then(|distros| {
            anyhow::ensure!(!distros.is_empty(), "未发现用户发行版");
            for distro in distros {
                let status = vela_core::bridge::doctor(&distro)?;
                println!("{distro}: {status}");
            }
            Ok(())
        });
        if let Err(error) = result {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(index) = std::env::args().position(|arg| arg == "--probe-engine") {
        let Some(id) = std::env::args().nth(index + 1) else {
            eprintln!("--probe-engine requires an id");
            std::process::exit(1);
        };
        match vela_core::home().and_then(vela_core::Core::open) {
            Ok(core) => match core.probe_engine(&id) {
                Ok(engine) => {
                    println!(
                        "{}",
                        serde_json::json!({"id":engine.id,"status":engine.status,"protocol":engine.protocol,"reason":engine.reason})
                    );
                    if engine.status != "verified" {
                        std::process::exit(1);
                    }
                }
                Err(error) => {
                    eprintln!("{error:#}");
                    std::process::exit(1);
                }
            },
            Err(error) => {
                eprintln!("{error:#}");
                std::process::exit(1);
            }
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
                theme.radius = px(radius::CONTROL);
                theme.radius_lg = px(radius::CARD);
                theme.background = rgb(CANVAS).into();
                theme.foreground = rgb(INK).into();
                theme.border = rgb(HAIRLINE).into();
                theme.input = rgb(HAIRLINE).into();
                theme.muted = rgb(SIDEBAR).into();
                theme.muted_foreground = rgb(SECONDARY).into();
                theme.title_bar = rgb(TITLEBAR).into();
                theme.title_bar_border = rgb(HAIRLINE).into();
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
