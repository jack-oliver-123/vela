//! 启动失败的可见报告。
//!
//! release 构建是 Windows GUI 子系统，没有控制台，`eprintln!` 用户完全看不到：
//! 双击无反应、无从排查。启动失败时把错误追加写到日志文件，并在 Windows 上
//! 弹原生对话框显示错误与日志路径；非 Windows 仍保留 stderr 输出。

use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// 日志文件名（位于 Vela home 目录下；home 不可用时退到系统临时目录）。
const LOG_FILE_NAME: &str = "startup-error.log";
/// 日志超过此大小时下次写入先截断，避免反复启动失败把日志无限撑大。
const MAX_LOG_BYTES: u64 = 256 * 1024;
/// 对话框里错误文本的上限，完整内容在日志里。
const MAX_DIALOG_ERROR_CHARS: usize = 2000;

/// 报告一次启动失败：写日志、输出 stderr、Windows 上弹原生对话框。
///
/// `home` 为已解析的 Vela home 目录；home 本身解析失败时传 `None`，
/// 日志改写系统临时目录。任何一步失败都不再抛错——此时进程即将退出，
/// 能让用户看到多少是多少。
pub fn report_startup_failure(error: &str, home: Option<&Path>) {
    let log_path = write_startup_log(error, home);
    let message = startup_failure_message(error, log_path.as_deref());
    eprintln!("{message}");
    show_native_dialog(&message, "Vela 无法启动");
}

/// 报告托盘创建失败后的降级运行（#159）：托盘只是可选系统集成，
/// 失败不阻止启动，但必须让用户知道本次无托盘、关窗将直接退出，
/// 并把原因写进同一日志文件。GUI 子系统下同样不能只 eprintln。
pub fn report_tray_failure(error: &str, home: &Path) {
    let log_path = write_log(
        &format!("系统托盘不可用，降级为无托盘运行：{error}"),
        Some(home),
    );
    let message = tray_failure_message(error, log_path.as_deref());
    eprintln!("{message}");
    show_native_dialog(&message, "Vela 托盘不可用");
}

/// 组装托盘降级说明：继续运行 + 关窗退出 + 日志路径。
fn tray_failure_message(error: &str, log_path: Option<&Path>) -> String {
    let error = truncate_chars(error, MAX_DIALOG_ERROR_CHARS);
    match log_path {
        Some(path) => format!(
            "系统托盘不可用（{error}），Vela 将继续运行；本次关闭窗口将直接退出，不会隐藏到托盘。\n\n错误已记录到日志文件：\n{}",
            path.display()
        ),
        None => format!(
            "系统托盘不可用（{error}），Vela 将继续运行；本次关闭窗口将直接退出，不会隐藏到托盘。\n\n（日志文件也无法写入。）"
        ),
    }
}

/// 组装给用户看的失败说明：错误本身 + 日志路径（或日志也写失败的说明）。
fn startup_failure_message(error: &str, log_path: Option<&Path>) -> String {
    let error = truncate_chars(error, MAX_DIALOG_ERROR_CHARS);
    match log_path {
        Some(path) => format!(
            "Vela 无法启动：{error}\n\n错误已记录到日志文件：\n{}",
            path.display()
        ),
        None => format!("Vela 无法启动：{error}\n\n（日志文件也无法写入。）"),
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let truncated: String = text.chars().take(max_chars).collect();
    format!("{truncated}…（完整错误见日志）")
}

fn write_startup_log(error: &str, home: Option<&Path>) -> Option<PathBuf> {
    write_log(&format!("Vela 无法启动：{error}"), home)
}

/// 把一行记录追加到日志文件，返回实际写入的路径。
///
/// 优先写 home 目录；home 未知或写入失败时退到临时目录。临时目录是共享的，
/// 文件名带进程号且以 create_new 独占创建，避免跟随预置的同名符号链接
/// 把日志追加到别的文件里。
fn write_log(text: &str, home: Option<&Path>) -> Option<PathBuf> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    let entry = format!("[unix:{timestamp}] {text}\n");
    if let Some(home) = home {
        let path = home.join(LOG_FILE_NAME);
        if append_log(&path, &entry, false).is_ok() {
            return Some(path);
        }
    }
    let path = std::env::temp_dir().join(format!("vela-startup-error-{}.log", std::process::id()));
    append_log(&path, &entry, true).ok().map(|()| path)
}

fn append_log(path: &Path, entry: &str, exclusive: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let oversized = std::fs::metadata(path)
        .map(|metadata| metadata.len() > MAX_LOG_BYTES)
        .unwrap_or(false);
    let mut options = OpenOptions::new();
    options.write(true);
    if exclusive {
        options.create_new(true);
    } else if oversized {
        options.create(true).truncate(true);
    } else {
        options.create(true).append(true);
    }
    let mut file = options.open(path)?;
    file.write_all(entry.as_bytes())
}

#[cfg(windows)]
fn show_native_dialog(message: &str, caption: &str) {
    use std::{ffi::OsStr, os::windows::ffi::OsStrExt};

    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(
            hwnd: *mut std::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            kind: u32,
        ) -> i32;
    }
    let text: Vec<u16> = OsStr::new(message)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let caption: Vec<u16> = OsStr::new(caption)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    const MB_OK: u32 = 0x0000_0000;
    const MB_ICONERROR: u32 = 0x0000_0010;
    const MB_SETFOREGROUND: u32 = 0x0001_0000;
    // SAFETY: text/caption 是以 0 结尾的宽字符串，调用期间保持存活；
    // hwnd 传空表示无父窗口，启动失败时本来就没有窗口。
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

#[cfg(not(windows))]
fn show_native_dialog(_message: &str, _caption: &str) {
    // 非 Windows 没有 GUI 子系统隐藏控制台的问题，stderr 已在
    // 报告函数里输出；日志文件同样已写。
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vela-startup-error-test-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn message_includes_error_and_log_path() {
        let message = startup_failure_message(
            "缺少用户主目录",
            Some(Path::new("/home/u/.vela/startup-error.log")),
        );
        assert!(message.contains("Vela 无法启动：缺少用户主目录"));
        assert!(message.contains("/home/u/.vela/startup-error.log"));
    }

    #[test]
    fn message_notes_when_log_also_failed() {
        let message = startup_failure_message("boom", None);
        assert!(message.contains("boom"));
        assert!(message.contains("日志文件也无法写入"));
    }

    #[test]
    fn tray_message_says_app_continues_and_close_exits() {
        let message = tray_failure_message(
            "缺少 Vela 图标",
            Some(Path::new("/home/u/.vela/startup-error.log")),
        );
        assert!(message.contains("系统托盘不可用（缺少 Vela 图标）"));
        assert!(message.contains("Vela 将继续运行"));
        assert!(message.contains("关闭窗口将直接退出"));
        assert!(message.contains("/home/u/.vela/startup-error.log"));
        let no_log = tray_failure_message("boom", None);
        assert!(no_log.contains("日志文件也无法写入"));
    }

    #[test]
    fn long_error_is_truncated_for_dialog() {
        let long = "错".repeat(MAX_DIALOG_ERROR_CHARS + 500);
        let message = startup_failure_message(&long, None);
        assert!(message.contains("完整错误见日志"));
        assert!(message.chars().count() < long.chars().count());
    }

    #[test]
    fn log_is_appended_under_home() {
        let home = test_dir("append");
        let first = write_startup_log("第一次失败", Some(&home)).expect("log path");
        assert_eq!(first, home.join(LOG_FILE_NAME));
        let second = write_startup_log("第二次失败", Some(&home)).expect("log path");
        assert_eq!(second, first);
        let content = std::fs::read_to_string(&first).expect("read log");
        assert!(content.contains("第一次失败"));
        assert!(content.contains("第二次失败"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn log_falls_back_to_temp_when_home_unusable() {
        // home 路径本身是一个普通文件：create_dir_all 必失败，应退到临时目录。
        let blocker = test_dir("blocker");
        std::fs::create_dir_all(blocker.parent().expect("parent")).expect("temp dir");
        std::fs::write(&blocker, b"not a directory").expect("blocker file");
        let path = write_startup_log("home 不可用", Some(&blocker)).expect("fallback log path");
        assert_eq!(path.parent(), Some(std::env::temp_dir().as_path()));
        let content = std::fs::read_to_string(&path).expect("read fallback log");
        assert!(content.contains("home 不可用"));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&blocker);
    }

    #[test]
    fn oversized_log_is_truncated_before_append() {
        let home = test_dir("oversized");
        std::fs::create_dir_all(&home).expect("home dir");
        std::fs::write(
            home.join(LOG_FILE_NAME),
            vec![b'x'; (MAX_LOG_BYTES + 1) as usize],
        )
        .expect("oversized log");
        let path = write_startup_log("新的失败", Some(&home)).expect("log path");
        let content = std::fs::read_to_string(&path).expect("read log");
        assert!(content.contains("新的失败"));
        assert!((content.len() as u64) <= MAX_LOG_BYTES);
        let _ = std::fs::remove_dir_all(&home);
    }
}
