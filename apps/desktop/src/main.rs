#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod github_checks;
mod startup_error;

use anyhow::{Context, Result};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, WindowEvent,
};
use vela_core::{bridge::Endpoint, Core};

/// 当前环境的名字、endpoint 与代次必须作为一个整体捕获/替换：
/// 分开加锁时，切换瞬间读到的名字与数据可能来自不同环境（issue #93）。
struct CurrentEnvironment<T> {
    name: String,
    endpoint: Arc<T>,
    generation: u64,
}

struct EnvironmentSlot<T> {
    current: Mutex<CurrentEnvironment<T>>,
}

impl<T> EnvironmentSlot<T> {
    fn new(name: String, endpoint: Arc<T>) -> Self {
        Self {
            current: Mutex::new(CurrentEnvironment {
                name,
                endpoint,
                generation: 0,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CurrentEnvironment<T>> {
        self.current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 原子捕获 (名字, endpoint, 代次)：三者必然属于同一次切换。
    fn capture(&self) -> (String, Arc<T>, u64) {
        let current = self.lock();
        (
            current.name.clone(),
            current.endpoint.clone(),
            current.generation,
        )
    }

    fn endpoint(&self) -> Arc<T> {
        self.lock().endpoint.clone()
    }

    /// 原子替换名字与 endpoint 并递增代次，返回新 endpoint。
    fn swap(&self, name: String, endpoint: Arc<T>) -> Arc<T> {
        let mut current = self.lock();
        current.name = name;
        current.endpoint = endpoint.clone();
        current.generation += 1;
        endpoint
    }
}

struct AppState {
    home: PathBuf,
    local: Arc<Core>,
    environment: EnvironmentSlot<Endpoint>,
    #[cfg(windows)]
    mcp_pipe: Mutex<Option<vela_core::mcp_pipe::Server>>,
    mcp_error: Mutex<Option<String>>,
}

impl AppState {
    fn new(home: PathBuf) -> Result<Self> {
        let local = Core::open(home.clone())?;
        let endpoint = Arc::new(Endpoint::Local(local.clone()));
        #[cfg(windows)]
        let (mcp_pipe, mcp_error) =
            match vela_core::mcp_pipe::Server::start(&home, endpoint.clone()) {
                Ok(server) => (Some(server), None),
                Err(error) => (None, Some(format!("{error:#}"))),
            };
        #[cfg(not(windows))]
        let mcp_error = Some("当前平台不支持 Windows Named Pipe 写入通道".into());
        Ok(Self {
            home,
            local,
            environment: EnvironmentSlot::new(String::new(), endpoint),
            #[cfg(windows)]
            mcp_pipe: Mutex::new(mcp_pipe),
            mcp_error: Mutex::new(mcp_error),
        })
    }

    fn endpoint(&self) -> Arc<Endpoint> {
        self.environment.endpoint()
    }

    /// MCP 写入通道当前错误：启动失败优先；启动成功但监听后来中断
    /// 时暴露管道健康状态（issue #142），恢复后自动消失。
    fn mcp_error(&self) -> Option<String> {
        if let Ok(error) = self.mcp_error.lock() {
            if error.is_some() {
                return error.clone();
            }
        }
        #[cfg(windows)]
        if let Ok(pipe) = self.mcp_pipe.lock() {
            if let Some(server) = pipe.as_ref() {
                return server.health_error();
            }
        }
        None
    }

    fn swap(&self, name: String, endpoint: Arc<Endpoint>) {
        let endpoint = self.environment.swap(name, endpoint);
        #[cfg(windows)]
        if let Ok(pipe) = self.mcp_pipe.lock() {
            if let Some(server) = pipe.as_ref() {
                server.switch(endpoint);
            }
        }
        #[cfg(not(windows))]
        drop(endpoint);
    }
}

fn restore(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn setup_tray(app: &tauri::App) -> Result<()> {
    let show = MenuItem::with_id(app, "show", "打开 Vela", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 Vela", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    let icon = app
        .default_window_icon()
        .cloned()
        .context("缺少 Vela 图标")?;
    TrayIconBuilder::new()
        .icon(icon)
        .tooltip("Vela")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => restore(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                restore(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn setup_window(app: &tauri::App) -> Result<()> {
    let window = app.get_webview_window("main").context("缺少主窗口")?;
    let hide = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            let _ = hide.hide();
        }
    });
    Ok(())
}

fn setup_watcher(handle: AppHandle) {
    std::thread::spawn(move || {
        let mut last: Option<u64> = None;
        let mut failing = false;
        loop {
            std::thread::sleep(Duration::from_millis(250));
            match handle.state::<AppState>().endpoint().revision() {
                Ok(revision) => {
                    // 断连恢复后即使 revision 未变也发一次变更，
                    // 让界面刷新确认数据，而不是继续显示旧快照。
                    if failing || last != Some(revision) {
                        if failing {
                            eprintln!("vela watcher: revision 读取已恢复");
                        }
                        last = Some(revision);
                        let _ = handle.emit("vela://changed", revision);
                    }
                    failing = false;
                }
                Err(error) => {
                    // 只在进入失败状态时记录一次，不静默吞掉也不刷屏；
                    // 界面侧的 revision 轮询会据此判定断连并提示用户。
                    if !failing {
                        eprintln!("vela watcher: revision 读取失败：{error:#}");
                    }
                    failing = true;
                }
            }
        }
    });
}

fn cli() -> Option<i32> {
    if std::env::args().nth(1).as_deref() == Some("--model-fixture") {
        return Some(if vela_core::kernel::run_model_fixture().is_err() {
            1
        } else {
            0
        });
    }
    if std::env::args().any(|arg| arg == "--mock-agent") {
        if let Err(error) = vela_core::run_mock_agent() {
            eprintln!("{error}");
            return Some(1);
        }
        return Some(0);
    }
    if std::env::args().any(|arg| arg == "--acp-fixture") {
        if let Err(error) = vela_core::run_fixture() {
            eprintln!("{error}");
            return Some(1);
        }
        return Some(0);
    }
    if std::env::args().any(|arg| arg == "--mcp-fixture") {
        if let Err(error) = vela_core::run_mcp_fixture() {
            eprintln!("{error}");
            return Some(1);
        }
        return Some(0);
    }
    if std::env::args().any(|arg| arg == "--doctor-json") {
        match vela_core::home().and_then(Core::doctor_report) {
            Ok(report) => {
                println!("{report}");
                return Some(0);
            }
            Err(error) => {
                eprintln!("{error:#}");
                return Some(1);
            }
        }
    }
    if std::env::args().nth(1).as_deref() == Some("--wsl-doctor") {
        #[cfg(windows)]
        {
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
                return Some(1);
            }
            return Some(0);
        }
        #[cfg(not(windows))]
        {
            eprintln!("当前平台不支持 WSL");
            return Some(1);
        }
    }
    if let Some(index) = std::env::args().position(|arg| arg == "--probe-engine") {
        let Some(id) = std::env::args().nth(index + 1) else {
            eprintln!("--probe-engine requires an id");
            return Some(1);
        };
        match vela_core::home().and_then(Core::open) {
            Ok(core) => match core.probe_engine(&id) {
                Ok(engine) => {
                    println!(
                        "{}",
                        serde_json::json!({"id":engine.id,"status":engine.status,"protocol":engine.protocol,"reason":engine.reason})
                    );
                    return Some(if engine.status == "verified" { 0 } else { 1 });
                }
                Err(error) => {
                    eprintln!("{error:#}");
                    return Some(1);
                }
            },
            Err(error) => {
                eprintln!("{error:#}");
                return Some(1);
            }
        }
    }
    None
}

fn main() {
    if let Some(code) = cli() {
        std::process::exit(code);
    }
    let home = match vela_core::home() {
        Ok(home) => home,
        Err(error) => {
            // GUI 子系统下没有控制台：写日志并弹原生对话框，不能只 eprintln。
            startup_error::report_startup_failure(&format!("{error:#}"), None);
            std::process::exit(1);
        }
    };
    let home_for_error = home.clone();
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            restore(app);
        }))
        .invoke_handler(commands::handler())
        .setup(move |app| {
            let state =
                AppState::new(home).map_err(|error| std::io::Error::other(format!("{error:#}")))?;
            app.manage(state);
            setup_window(app)?;
            setup_tray(app)?;
            setup_watcher(app.handle().clone());
            Ok(())
        })
        .run(tauri::generate_context!());
    if let Err(error) = result {
        startup_error::report_startup_failure(
            &format!("{error:#}"),
            Some(home_for_error.as_path()),
        );
        std::process::exit(1);
    }
}

#[cfg(test)]
mod environment_slot_tests {
    use super::EnvironmentSlot;
    use std::sync::Arc;

    #[test]
    fn capture_keeps_name_endpoint_and_generation_from_one_swap() {
        let slot = EnvironmentSlot::new("local".into(), Arc::new(0_u64));
        let (name, endpoint, generation) = slot.capture();
        assert_eq!((name.as_str(), *endpoint, generation), ("local", 0, 0));

        slot.swap("Ubuntu".into(), Arc::new(1_u64));
        // 切换前捕获的快照仍是旧环境整体，不被新名字污染。
        assert_eq!((name.as_str(), *endpoint, generation), ("local", 0, 0));
        let (name, endpoint, generation) = slot.capture();
        assert_eq!((name.as_str(), *endpoint, generation), ("Ubuntu", 1, 1));

        slot.swap(String::new(), Arc::new(2_u64));
        let (name, endpoint, generation) = slot.capture();
        assert_eq!((name.as_str(), *endpoint, generation), ("", 2, 2));
    }

    #[test]
    fn concurrent_swaps_never_mix_name_and_endpoint() {
        // 名字编码 endpoint 值：任何一次捕获里两者不一致即为跨环境混合。
        let slot = Arc::new(EnvironmentSlot::new("env-0".into(), Arc::new(0_u64)));
        let writer = {
            let slot = slot.clone();
            std::thread::spawn(move || {
                for value in 1..=1000_u64 {
                    slot.swap(format!("env-{value}"), Arc::new(value));
                }
            })
        };
        let mut last_generation = 0;
        while !writer.is_finished() {
            let (name, endpoint, generation) = slot.capture();
            assert_eq!(name, format!("env-{endpoint}"));
            assert!(generation >= last_generation);
            last_generation = generation;
        }
        writer.join().unwrap();
        let (name, endpoint, generation) = slot.capture();
        assert_eq!(
            (name.as_str(), *endpoint, generation),
            ("env-1000", 1000, 1000)
        );
    }
}
