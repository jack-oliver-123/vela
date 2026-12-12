use std::{env, os::windows::process::CommandExt, process::Command, thread, time::Duration};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::System::Threading::*;

#[derive(serde::Deserialize)]
pub struct Daemon {
    pid: u32,
    pub port: u16,
}

pub fn launch(port: u16) -> super::Result<Daemon> {
    let exe = env::current_exe()?;
    let root = exe.parent().ok_or("找不到安装目录")?;
    let output = Command::new(root.join("node.exe"))
        .arg(root.join("app/src/vela.cjs"))
        .args(["--desktop", "--port", &port.to_string()])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr)
            .trim()
            .to_owned()
            .into());
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn wait_exit(pid: u32) -> super::Result<()> {
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, false, pid)?;
        let status = WaitForSingleObject(handle, INFINITE);
        CloseHandle(handle)?;
        if status != WAIT_OBJECT_0 {
            return Err("无法监视 velad 进程".into());
        }
    }
    Ok(())
}

pub fn supervise(mut daemon: Daemon) {
    thread::spawn(move || {
        let mut failures = 0;
        loop {
            let since = std::time::Instant::now();
            if let Err(error) = wait_exit(daemon.pid) {
                super::alert(&format!("velad 监护失败：{error}"));
                return;
            }
            if since.elapsed() > Duration::from_secs(30) {
                failures = 0;
            }
            if failures == 3 {
                super::alert("velad 反复退出，已停止重试。请检查 velad.log 后重启桌面端。");
                return;
            }
            failures += 1;
            thread::sleep(Duration::from_millis(250 * failures));
            match launch(daemon.port) {
                Ok(next) if next.port == daemon.port => daemon = next,
                Ok(_) => {
                    super::alert("velad 端口已更改，请重启桌面端。");
                    return;
                }
                Err(error) => {
                    super::alert(&format!("velad 重启失败：{error}"));
                    return;
                }
            }
        }
    });
}
