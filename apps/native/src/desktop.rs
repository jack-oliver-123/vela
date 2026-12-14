use anyhow::{bail, Context, Result};
use gpui_kit::{App, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::RefCell;
use tray_icon::{
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};
use windows::{
    core::{w, HSTRING},
    Data::Xml::Dom::XmlDocument,
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
        UI::{
            Input::KeyboardAndMouse::*,
            Shell::{
                DefSubclassProc, ITaskbarList3, RemoveWindowSubclass, SetWindowSubclass,
                TaskbarList,
            },
            WindowsAndMessaging::*,
        },
    },
    UI::Notifications::{ToastNotification, ToastNotificationManager},
};
use winreg::{enums::HKEY_CURRENT_USER, RegKey};

#[derive(Clone, Copy, PartialEq)]
pub enum Action {
    Restore,
    Palette,
    Sidebar,
    Review,
    Today,
    Theme,
    Quit,
}

const SHORTCUTS: [(VIRTUAL_KEY, &str, Action); 3] = [
    (VK_K, "Ctrl+K", Action::Palette),
    (VK_B, "Ctrl+B", Action::Sidebar),
    (VK_OEM_5, "Ctrl+\\", Action::Review),
];

thread_local! {
    static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn shortcut(
    hwnd: HWND,
    message: u32,
    key: WPARAM,
    data: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if message == WM_KEYDOWN
        && data.0 & (1 << 30) == 0
        && GetForegroundWindow() == hwnd
        && GetKeyState(VK_CONTROL.0 as i32) < 0
        && GetKeyState(VK_SHIFT.0 as i32) < 0
        && GetKeyState(VK_MENU.0 as i32) >= 0
    {
        let action = match VIRTUAL_KEY(key.0 as u16) {
            VK_T => Some(Action::Today),
            VK_D => Some(Action::Theme),
            _ => None,
        };
        if let Some(action) = action {
            ACTIONS.with(|actions| actions.borrow_mut().push(action));
            return LRESULT(0);
        }
    }
    if message == WM_HOTKEY {
        if let Some((_, _, action)) = SHORTCUTS.get(key.0.wrapping_sub(1)) {
            ACTIONS.with(|actions| actions.borrow_mut().push(*action));
            return LRESULT(0);
        }
    }
    DefSubclassProc(hwnd, message, key, data)
}

pub struct Desktop {
    hwnd: HWND,
    _tray: TrayIcon,
    notifications: CheckMenuItem,
    registered: Vec<i32>,
    badge: bool,
}

impl Desktop {
    pub fn install(window: &Window, cx: &App) -> Result<Self> {
        let handle =
            HasWindowHandle::window_handle(window).map_err(|error| anyhow::anyhow!("{error}"))?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            bail!("未找到 Windows 主窗口");
        };
        let hwnd = HWND(handle.hwnd.get() as *mut _);
        let open = MenuItem::with_id("open", "打开 Vela", true, None);
        let notifications = CheckMenuItem::with_id("notify", "后台审批通知", true, true, None);
        let quit = MenuItem::with_id("quit", "退出 Vela", true, None);
        let menu = Menu::with_items(&[&open, &notifications, &quit])?;
        let tray = TrayIconBuilder::new()
            .with_icon(Icon::from_resource(32512, None)?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Vela · 打开工作区")
            .build()?;
        let mut registered = Vec::new();
        if unsafe { SetWindowSubclass(hwnd, Some(shortcut), 1, 0) }.as_bool() {
            for (index, (key, _, _)) in SHORTCUTS.iter().enumerate() {
                let id = index as i32 + 1;
                if unsafe {
                    RegisterHotKey(Some(hwnd), id, MOD_CONTROL | MOD_NOREPEAT, key.0.into())
                }
                .is_ok()
                {
                    registered.push(id);
                }
            }
        }
        window.on_window_should_close(cx, move |_, _| {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            false
        });
        Ok(Self {
            hwnd,
            _tray: tray,
            notifications,
            registered,
            badge: false,
        })
    }

    pub fn warning(&self) -> String {
        let missing: Vec<_> = SHORTCUTS
            .iter()
            .enumerate()
            .filter(|(index, _)| !self.registered.contains(&(*index as i32 + 1)))
            .map(|(_, (_, label, _))| *label)
            .collect();
        if missing.is_empty() {
            String::new()
        } else {
            format!(
                "全局快捷键 {} 注册失败，可点击顶栏命令。",
                missing.join("、")
            )
        }
    }

    pub fn actions(&mut self) -> Vec<Action> {
        let mut actions = ACTIONS.with(|queue| queue.take());
        for event in MenuEvent::receiver().try_iter() {
            match event.id.0.as_str() {
                "open" => actions.push(Action::Restore),
                "quit" => actions.push(Action::Quit),
                _ => {}
            }
        }
        for event in TrayIconEvent::receiver().try_iter() {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                actions.push(Action::Restore);
            }
        }
        if !actions.is_empty() && !actions.contains(&Action::Quit) {
            unsafe {
                let show = if IsIconic(self.hwnd).as_bool() {
                    SW_RESTORE
                } else {
                    SW_SHOW
                };
                let _ = ShowWindow(self.hwnd, show);
                let _ = SetForegroundWindow(self.hwnd);
            }
            self.badge = false;
        }
        actions
    }

    pub fn attention(&mut self, pending: bool, added: bool) -> Result<()> {
        let background =
            unsafe { GetForegroundWindow() != self.hwnd || IsIconic(self.hwnd).as_bool() };
        let notification = if added && background && self.notifications.is_checked() {
            toast().context("无法发送审批通知")
        } else {
            Ok(())
        };
        if self.badge != pending {
            overlay(self.hwnd, pending).context("无法更新任务栏角标")?;
            self.badge = pending;
        }
        notification
    }

    pub fn shortcuts(&self) -> String {
        if self.registered.is_empty() {
            return "系统热键不可用，请使用窗口内 Ctrl+K / Ctrl+B / Ctrl+\\。".into();
        }
        let available = self
            .registered
            .iter()
            .map(|id| SHORTCUTS[*id as usize - 1].1)
            .collect::<Vec<_>>();
        let missing = SHORTCUTS
            .iter()
            .enumerate()
            .filter(|(index, _)| !self.registered.contains(&(*index as i32 + 1)))
            .map(|(_, item)| item.1)
            .collect::<Vec<_>>();
        if missing.is_empty() {
            format!("系统热键：{}", available.join(" · "))
        } else {
            format!(
                "系统热键可用：{}；冲突：{}（窗口内入口仍可用）",
                available.join(" · "),
                missing.join(" · ")
            )
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe {
            for id in &self.registered {
                let _ = UnregisterHotKey(Some(self.hwnd), *id);
            }
            let _ = RemoveWindowSubclass(self.hwnd, Some(shortcut), 1);
        }
    }
}

fn overlay(hwnd: HWND, pending: bool) -> Result<()> {
    let taskbar: ITaskbarList3 =
        unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)? };
    unsafe {
        taskbar.HrInit()?;
    }
    if !pending {
        unsafe {
            taskbar.SetOverlayIcon(hwnd, HICON::default(), w!(""))?;
        }
        return Ok(());
    }
    let mut pixels = [0u8; 16 * 16 * 4];
    for (index, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let col = index as i32 % 16;
        let row = index as i32 / 16;
        if (2 * col - 15).pow(2) + (2 * row - 15).pow(2) <= 169 {
            pixel.copy_from_slice(&[6, 119, 217, 255]);
        }
    }
    unsafe {
        let icon = CreateIcon(None, 16, 16, 1, 32, [0u8; 32].as_ptr(), pixels.as_ptr())?;
        let result = taskbar.SetOverlayIcon(hwnd, icon, w!("Vela 有待处理任务"));
        DestroyIcon(icon)?;
        result?;
    }
    Ok(())
}

fn toast() -> Result<()> {
    let id = "dev.vela.native";
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(format!(r"Software\Classes\AppUserModelId\{id}"))?;
    key.set_value("DisplayName", &"Vela")?;
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(r#"<toast><visual><binding template="ToastGeneric"><text>Vela 有任务需要处理</text><text>请打开工作区查看。</text></binding></visual></toast>"#))?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(id))?;
    notifier.Show(&ToastNotification::CreateToastNotification(&xml)?)?;
    Ok(())
}
