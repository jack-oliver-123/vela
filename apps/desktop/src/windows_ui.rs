use tauri::{image::Image, WebviewWindow};
use windows::core::HSTRING;
use windows::Data::Xml::Dom::XmlDocument;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use winreg::{enums::HKEY_CURRENT_USER, RegKey};

pub fn toast() -> super::Result<()> {
    let id = "dev.vela.desktop";
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(format!(r"Software\Classes\AppUserModelId\{id}"))?;
    key.set_value("DisplayName", &"Vela")?;
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(r#"<toast><visual><binding template="ToastGeneric"><text>Vela 有任务需要处理</text><text>请打开工作区查看。</text></binding></visual></toast>"#))?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(id))?;
    notifier.Show(&ToastNotification::CreateToastNotification(&xml)?)?;
    Ok(())
}

pub fn badge() -> Image<'static> {
    let mut pixels = vec![0; 16 * 16 * 4];
    for row in 0..16_i32 {
        for col in 0..16_i32 {
            let distance = (2 * row - 15).pow(2) + (2 * col - 15).pow(2);
            let offset = ((row * 16 + col) * 4) as usize;
            if distance <= 225 {
                let color = if distance <= 169 {
                    [217, 119, 6, 255]
                } else {
                    [255; 4]
                };
                pixels[offset..offset + 4].copy_from_slice(&color);
            }
        }
    }
    Image::new_owned(pixels, 16, 16)
}

pub fn hotkeys(window: WebviewWindow) {
    std::thread::spawn(move || {
        let keys = [
            (VK_K, "palette.open"),
            (VK_B, "layout.toggleSidebar"),
            (VK_OEM_5, "layout.toggleReview"),
        ];
        let mut registered = 0;
        for (index, (key, _)) in keys.iter().enumerate() {
            let result = unsafe {
                RegisterHotKey(
                    None,
                    index as i32 + 1,
                    MOD_CONTROL | MOD_NOREPEAT,
                    key.0 as u32,
                )
            };
            if result.is_ok() {
                registered += 1;
            }
        }
        if registered < keys.len() {
            super::alert("部分全局快捷键已被占用，可在 Vela 窗口内使用对应命令。");
        }
        let mut message = MSG::default();
        while registered > 0
            && unsafe { GetMessageW(&mut message, None, WM_HOTKEY, WM_HOTKEY) }.0 > 0
        {
            if let Some((_, action)) = keys.get(message.wParam.0.wrapping_sub(1)) {
                let script = format!(
                    "window.dispatchEvent(new CustomEvent('vela:shortcut', {{detail:'{action}'}}))"
                );
                if let Err(error) = super::restore(&window).and_then(|_| window.eval(script)) {
                    super::alert(&error.to_string());
                }
            }
        }
    });
}
