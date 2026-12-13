#![cfg(windows)]

use std::{
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::BOOL,
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, WPARAM},
        System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, IsWindow, IsWindowVisible, PostMessageW,
            WM_CLOSE, WM_HOTKEY,
        },
    },
};

struct WindowLookup {
    pid: u32,
    found: isize,
}

struct TestApp(std::process::Child);

impl Drop for TestApp {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

unsafe extern "system" fn collect_visible(hwnd: HWND, data: LPARAM) -> BOOL {
    let lookup = &mut *(data.0 as *mut WindowLookup);
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == lookup.pid && unsafe { IsWindowVisible(hwnd) }.as_bool() {
        lookup.found = hwnd.0 as isize;
        return BOOL(0);
    }
    BOOL(1)
}

fn visible_window(pid: u32) -> Option<HWND> {
    let mut lookup = WindowLookup { pid, found: 0 };
    unsafe {
        let _ = EnumWindows(
            Some(collect_visible),
            LPARAM(&mut lookup as *mut _ as isize),
        );
    }
    if lookup.found == 0 {
        None
    } else {
        Some(HWND(lookup.found as *mut _))
    }
}

fn wait_for_window(pid: u32) -> HWND {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(hwnd) = visible_window(pid) {
            return hwnd;
        }
        assert!(Instant::now() < deadline, "主窗口未出现");
        thread::sleep(Duration::from_millis(100));
    }
}

fn wait_until(mut done: impl FnMut() -> bool, message: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{message}");
        thread::sleep(Duration::from_millis(50));
    }
}

fn launch() -> (TestApp, tempfile::TempDir) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .canonicalize()
        .unwrap();
    let home = tempfile::Builder::new()
        .prefix("vela-desktop-smoke-")
        .tempdir_in(root)
        .unwrap();
    let child = TestApp(
        Command::new(env!("CARGO_BIN_EXE_vela"))
            .env("VELA_HOME", home.path())
            .creation_flags(0x08000000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    (child, home)
}

#[test]
#[ignore = "requires an interactive Windows desktop session and a release build"]
fn idle_private_bytes() {
    let (child, _home) = launch();
    let hwnd = wait_for_window(child.0.id());
    let mut peak = 0;
    for seconds in (5..=30).step_by(5) {
        thread::sleep(Duration::from_secs(5));
        assert!(unsafe { IsWindowVisible(hwnd) }.as_bool());
        let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = size_of_val(&counters) as u32;
        unsafe {
            GetProcessMemoryInfo(
                HANDLE(child.0.as_raw_handle()),
                std::ptr::from_mut(&mut counters).cast(),
                size,
            )
            .unwrap()
        };
        println!("idle {seconds}s private_bytes={}", counters.PrivateUsage);
        peak = peak.max(counters.PrivateUsage);
    }
    assert!(peak < 100_000_000, "空载私有内存超过 100 MB：{peak}");
}

#[test]
#[ignore = "requires an interactive Windows desktop session"]
fn close_hides_window_and_hotkey_restores_the_same_process() {
    let (mut child, _home) = launch();
    let pid = child.0.id();
    let hwnd = wait_for_window(pid);
    for round in 1..=3 {
        unsafe {
            PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
        }
        wait_until(
            || !unsafe { IsWindowVisible(hwnd) }.as_bool(),
            &format!("round {round}: window did not hide"),
        );
        assert!(child.0.try_wait().unwrap().is_none(), "关窗后进程退出");
        unsafe {
            PostMessageW(Some(hwnd), WM_HOTKEY, WPARAM(round), LPARAM(0)).unwrap();
        }
        wait_until(
            || unsafe { IsWindowVisible(hwnd) }.as_bool(),
            &format!("round {round}: hotkey did not restore window"),
        );
        assert!(unsafe { IsWindow(Some(hwnd)) }.as_bool());
        assert_eq!(visible_window(pid), Some(hwnd));
    }
}
