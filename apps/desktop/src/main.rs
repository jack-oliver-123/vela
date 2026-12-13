#![windows_subsystem = "windows"]

mod daemon;
mod windows_ui;

use tauri::ipc::CapabilityBuilder;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use windows::core::{w, HSTRING};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn alert(message: &str) {
    eprintln!("{message}");
    unsafe { MessageBoxW(None, &HSTRING::from(message), w!("Vela"), MB_ICONERROR) };
}

fn restore(window: &WebviewWindow) -> tauri::Result<()> {
    window.show()?;
    window.unminimize()?;
    window.set_focus()
}

#[tauri::command]
fn desktop(window: WebviewWindow, action: &str) -> std::result::Result<(), String> {
    match action {
        "drag" => window.start_dragging(),
        "minimize" => window.minimize(),
        "maximize" => window.is_maximized().and_then(|maximized| {
            if maximized {
                window.unmaximize()
            } else {
                window.maximize()
            }
        }),
        "hide" => window.hide(),
        "attention" => window.set_overlay_icon(Some(windows_ui::badge())),
        "clear" => window.set_overlay_icon(None),
        "toast" => return windows_ui::toast().map_err(|error| error.to_string()),
        _ => return Err("未知桌面操作".into()),
    }
    .map_err(|error| error.to_string())
}

fn setup(app: &mut tauri::App) -> Result<()> {
    let port = std::env::var("VELA_PORT")
        .unwrap_or_else(|_| "47810".into())
        .parse()?;
    let daemon = daemon::launch(port)?;
    let url: tauri::Url = format!("http://127.0.0.1:{}/", daemon.port).parse()?;
    let origin = url.origin();
    app.add_capability(
        CapabilityBuilder::new("workspace")
            .window("main")
            .local(false)
            .remote(url.to_string())
            .permission("allow-desktop"),
    )?;
    let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url));
    if let Some(home) = std::env::var_os("VELA_HOME").filter(|path| !path.is_empty()) {
        builder = builder.data_directory(std::path::absolute(home)?.join("webview2"));
    }
    let window = builder
        .title("Vela")
        .decorations(false)
        .inner_size(1280.0, 820.0)
        .min_inner_size(840.0, 540.0)
        .on_navigation(move |next| next.origin() == origin)
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .initialization_script("window.velaDesktop = action => window.__TAURI_INTERNALS__.invoke('desktop', { action });")
        .build()?;
    let hide = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            if let Err(error) = hide.hide() {
                alert(&error.to_string());
            }
        }
    });
    let show = MenuItem::with_id(app, "show", "打开 Vela", true, None::<&str>)?;
    let quit = MenuItem::with_id(
        app,
        "quit",
        "退出桌面端（保留后台任务）",
        true,
        None::<&str>,
    )?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    let reopen = window.clone();
    let click = window.clone();
    TrayIconBuilder::new()
        .icon(app.default_window_icon().ok_or("缺少 Vela 图标")?.clone())
        .tooltip("Vela")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "show" => {
                if let Err(error) = restore(&reopen) {
                    alert(&error.to_string());
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(move |_, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                if let Err(error) = restore(&click) {
                    alert(&error.to_string());
                }
            }
        })
        .build(app)?;
    windows_ui::hotkeys(window);
    daemon::supervise(daemon);
    Ok(())
}

fn main() {
    if let Err(error) = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![desktop])
        .setup(|app| {
            if let Err(error) = setup(app) {
                alert(&format!("无法启动 Vela：{error}"));
                app.handle().exit(1);
            }
            Ok(())
        })
        .run(tauri::generate_context!())
    {
        alert(&format!("无法启动 Vela：{error}"));
    }
}
