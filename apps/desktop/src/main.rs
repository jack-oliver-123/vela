#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod github_checks;
mod startup_error;

use anyhow::{Context, Result};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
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
    let app_name = vela_core::app_name();
    let show = MenuItem::with_id(app, "show", format!("打开 {app_name}"), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", format!("退出 {app_name}"), true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    let icon = app
        .default_window_icon()
        .cloned()
        .context("缺少 Vela 图标")?;
    TrayIconBuilder::new()
        .icon(icon)
        .tooltip(app_name)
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

/// 关窗动作取决于托盘是否可用：有托盘时隐藏到托盘（核心任务继续
/// 运行，从托盘恢复/退出）；托盘创建失败降级为无托盘运行时，关窗
/// 必须直接退出——否则窗口被隐藏后没有任何恢复或退出入口（#159）。
#[derive(Debug, PartialEq, Eq)]
enum CloseAction {
    HideToTray,
    Exit,
}

fn close_action(tray_available: bool) -> CloseAction {
    if tray_available {
        CloseAction::HideToTray
    } else {
        CloseAction::Exit
    }
}

fn setup_window(app: &tauri::App, tray_available: bool) -> Result<()> {
    let window = app.get_webview_window("main").context("缺少主窗口")?;
    window.set_title(vela_core::app_name())?;
    let hide = window.clone();
    let handle = app.handle().clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            match close_action(tray_available) {
                CloseAction::HideToTray => {
                    api.prevent_close();
                    let _ = hide.hide();
                }
                // 无托盘时不拦截关闭并明确退出，与托盘「退出 Vela」
                // 同一路径，不留无窗口的后台进程。
                CloseAction::Exit => handle.exit(0),
            }
        }
    });
    Ok(())
}

/// 本地 endpoint 的 revision 是进程内原子读，250ms 轮询没有通道成本，
/// 保持原有的实时变更通知节奏。
const WATCHER_LOCAL_INTERVAL: Duration = Duration::from_millis(250);
/// WSL endpoint 的每次 revision 都是一次 bridge 往返，与用户操作共用
/// 同一连接（issue #157）：降频到远低于前端 1.2s 单飞轮询的量级，
/// 前端轮询负责实时刷新与断连判定，watcher 只作低频兜底与恢复通知，
/// 不再每秒 4 次与 stop/decide 等用户操作抢通道。
const WATCHER_WSL_INTERVAL: Duration = Duration::from_secs(5);

fn watcher_interval(is_wsl: bool) -> Duration {
    if is_wsl {
        WATCHER_WSL_INTERVAL
    } else {
        WATCHER_LOCAL_INTERVAL
    }
}

/// watcher 的纯状态机：按当前 endpoint 类型决定是否到期轮询，
/// 环境代次变化（本地↔WSL 切换）时重置，避免拿旧环境的 revision
/// 与新环境比较、或把旧环境的失败状态带进新环境。
#[derive(Default)]
struct WatcherTracker {
    generation: Option<u64>,
    last: Option<u64>,
    failing: bool,
    last_poll: Option<Instant>,
}

impl WatcherTracker {
    /// 当前代次是否到期轮询。代次变化视为新环境：清空上次 revision、
    /// 失败状态与轮询时刻，立即到期，让新环境尽快发出一次变更通知。
    fn due(&mut self, generation: u64, is_wsl: bool, now: Instant) -> bool {
        if self.generation != Some(generation) {
            self.generation = Some(generation);
            self.last = None;
            self.failing = false;
            self.last_poll = None;
        }
        match self.last_poll {
            None => true,
            Some(last_poll) => now.saturating_duration_since(last_poll) >= watcher_interval(is_wsl),
        }
    }

    /// 记录一次成功读取，返回是否应发出变更通知：首次读到、revision
    /// 变化、或断连恢复后（即使 revision 未变也要刷新确认，issue #94）。
    fn record_success(&mut self, revision: u64, now: Instant) -> bool {
        let emit = self.failing || self.last != Some(revision);
        if self.failing {
            eprintln!("vela watcher: revision 读取已恢复");
        }
        self.last = Some(revision);
        self.failing = false;
        self.last_poll = Some(now);
        emit
    }

    /// 记录一次失败，返回是否应记录日志：只在进入失败状态时记一次，
    /// 不静默吞掉也不刷屏（issue #94）；界面侧轮询负责断连提示。
    fn record_failure(&mut self, now: Instant) -> bool {
        let log = !self.failing;
        self.failing = true;
        self.last_poll = Some(now);
        log
    }
}

fn setup_watcher(handle: AppHandle) {
    std::thread::spawn(move || {
        let mut tracker = WatcherTracker::default();
        loop {
            // 以本地间隔为节拍醒来检查当前环境；WSL 下绝大多数节拍
            // 只做本地判断、不发 bridge 请求，切换回本地后也能在
            // 一个节拍内恢复 250ms 轮询。
            std::thread::sleep(WATCHER_LOCAL_INTERVAL);
            let (_, endpoint, generation) = handle.state::<AppState>().environment.capture();
            if !tracker.due(generation, endpoint.is_wsl(), Instant::now()) {
                continue;
            }
            let result = endpoint.revision();
            // 读取期间发生环境切换时，结果属于旧环境：不更新状态、
            // 不发通知，下一节拍按新代次重置并立即轮询新环境。
            if handle.state::<AppState>().environment.capture().2 != generation {
                continue;
            }
            match result {
                Ok(revision) => {
                    if tracker.record_success(revision, Instant::now()) {
                        let _ = handle.emit("vela://changed", revision);
                    }
                }
                Err(error) => {
                    if tracker.record_failure(Instant::now()) {
                        eprintln!("vela watcher: revision 读取失败：{error:#}");
                    }
                }
            }
        }
    });
}

fn cli() -> Option<i32> {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("{} {}", vela_core::app_name(), vela_core::VERSION);
        return Some(0);
    }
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
    let home_for_tray = home.clone();
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            restore(app);
        }))
        .invoke_handler(commands::handler())
        .setup(move |app| {
            let state =
                AppState::new(home).map_err(|error| std::io::Error::other(format!("{error:#}")))?;
            app.manage(state);
            // 托盘是可选的系统集成：图标缺失或 TrayIconBuilder 失败
            // 不得让主窗口可用的应用整体启动失败（#159）。失败时降级
            // 为无托盘运行、向用户提示并写日志，关窗随之改为直接退出。
            let tray_available = match setup_tray(app) {
                Ok(()) => true,
                Err(error) => {
                    startup_error::report_tray_failure(
                        &format!("{error:#}"),
                        home_for_tray.as_path(),
                    );
                    false
                }
            };
            setup_window(app, tray_available)?;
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
mod watcher_tests {
    use super::{watcher_interval, WatcherTracker, WATCHER_LOCAL_INTERVAL, WATCHER_WSL_INTERVAL};
    use std::time::{Duration, Instant};

    #[test]
    fn wsl_watcher_interval_is_far_below_the_frontend_poll_rate() {
        // 本地保持 250ms；WSL 每次轮询都是 bridge 往返，间隔必须
        // 不小于前端 1.2s 单飞轮询，不能再每秒 4 次抢通道（#157）。
        assert_eq!(watcher_interval(false), Duration::from_millis(250));
        assert_eq!(watcher_interval(false), WATCHER_LOCAL_INTERVAL);
        assert_eq!(watcher_interval(true), WATCHER_WSL_INTERVAL);
        assert!(watcher_interval(true) >= Duration::from_millis(1200));
    }

    #[test]
    fn due_gates_polls_by_the_current_endpoint_interval() {
        let start = Instant::now();
        let mut tracker = WatcherTracker::default();
        // 首次立即到期；记录后本地 250ms 内不到期、到期后才轮询。
        assert!(tracker.due(0, false, start));
        assert!(tracker.record_failure(start));
        assert!(!tracker.due(0, false, start + Duration::from_millis(249)));
        assert!(tracker.due(0, false, start + Duration::from_millis(250)));

        // WSL 下同一时刻序列被 5s 间隔挡住，不发 bridge 请求。
        let mut tracker = WatcherTracker::default();
        assert!(tracker.due(1, true, start));
        assert!(tracker.record_success(7, start));
        assert!(!tracker.due(1, true, start + Duration::from_millis(250)));
        assert!(!tracker.due(1, true, start + Duration::from_millis(1200)));
        assert!(tracker.due(1, true, start + WATCHER_WSL_INTERVAL));
    }

    #[test]
    fn generation_switch_resets_revision_failure_and_schedule() {
        let start = Instant::now();
        let mut tracker = WatcherTracker::default();
        assert!(tracker.due(0, false, start));
        assert!(tracker.record_success(7, start));
        assert!(tracker.due(0, false, start + WATCHER_LOCAL_INTERVAL));
        assert!(tracker.record_failure(start + WATCHER_LOCAL_INTERVAL));

        // 切到 WSL（新代次）：立即到期一次，且旧 revision/失败状态
        // 不带入新环境——同值 revision 也要发通知，失败重新记日志。
        let switched = start + WATCHER_LOCAL_INTERVAL + Duration::from_millis(1);
        assert!(tracker.due(1, true, switched));
        assert!(tracker.record_success(7, switched));
        assert!(tracker.due(1, true, switched + WATCHER_WSL_INTERVAL));
        assert!(tracker.record_failure(switched + WATCHER_WSL_INTERVAL));

        // 切回本地：同样立即到期，恢复 250ms 节奏。
        let back = switched + WATCHER_WSL_INTERVAL + Duration::from_millis(1);
        assert!(tracker.due(2, false, back));
        assert!(tracker.record_success(7, back));
        assert!(!tracker.due(2, false, back + Duration::from_millis(249)));
        assert!(tracker.due(2, false, back + WATCHER_LOCAL_INTERVAL));
    }

    #[test]
    fn success_emits_on_change_and_recovery_failure_logs_once() {
        let start = Instant::now();
        let mut tracker = WatcherTracker::default();
        assert!(tracker.due(0, true, start));
        assert!(tracker.record_success(1, start));
        // revision 未变不重复通知。
        assert!(!tracker.record_success(1, start + WATCHER_WSL_INTERVAL));
        assert!(tracker.record_success(2, start + WATCHER_WSL_INTERVAL * 2));
        // 失败只记一次日志；恢复后即使 revision 未变也发通知（#94）。
        assert!(tracker.record_failure(start + WATCHER_WSL_INTERVAL * 3));
        assert!(!tracker.record_failure(start + WATCHER_WSL_INTERVAL * 4));
        assert!(tracker.record_success(2, start + WATCHER_WSL_INTERVAL * 5));
        assert!(!tracker.record_success(2, start + WATCHER_WSL_INTERVAL * 6));
    }
}

#[cfg(test)]
mod close_action_tests {
    use super::{close_action, CloseAction};

    #[test]
    fn close_hides_only_when_tray_is_available() {
        // 有托盘：关窗隐藏到托盘，可从托盘恢复/退出。
        assert_eq!(close_action(true), CloseAction::HideToTray);
        // 托盘创建失败降级无托盘：关窗直接退出，绝不隐藏成
        // 既打不开也退不掉的后台进程（#159）。
        assert_eq!(close_action(false), CloseAction::Exit);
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
