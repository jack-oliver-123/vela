//! Failure reporting for GUI starts, before a Tauri window exists.
pub(super) fn report(detail: &str) {
    eprintln!("Vela 无法启动：{detail}");
    #[cfg(windows)]
    show_dialog();
}

#[cfg(any(windows, test))]
const TITLE: &str = "Vela 无法启动";
#[cfg(any(windows, test))]
const GUIDANCE: &str =
    "请检查 Vela 数据目录是否可访问，然后重新启动。若问题持续，可用命令行启动查看详细错误。";

#[cfg(any(windows, test))]
fn wide_string(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn show_dialog() {
    use std::ffi::c_void;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(owner: *mut c_void, text: *const u16, title: *const u16, flags: u32) -> i32;
    }
    const MB_ICONERROR: u32 = 0x10;
    let title = wide_string(TITLE);
    let text = wide_string(GUIDANCE);
    // SAFETY: both vectors remain live and nul-terminated for the synchronous
    // MessageBoxW call. A null owner denotes a standalone dialog.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_ICONERROR,
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_dialog_uses_fixed_human_guidance_and_terminated_unicode() {
        for message in [TITLE, GUIDANCE] {
            let encoded = wide_string(message);
            assert_eq!(encoded.last(), Some(&0));
            assert!(!encoded[..encoded.len() - 1].contains(&0));
            assert_eq!(
                String::from_utf16(&encoded[..encoded.len() - 1]).unwrap(),
                message
            );
        }
        assert!(GUIDANCE.contains("数据目录"));
    }
}
