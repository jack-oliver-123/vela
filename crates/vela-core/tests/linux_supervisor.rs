#![cfg(target_os = "linux")]

use anyhow::{ensure, Context, Result};
use std::{
    fs,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn wait_until(mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn alive(pid: i32) -> bool {
    Path::new("/proc").join(pid.to_string()).exists()
}

fn signal(pid: i32, signal: libc::c_int) {
    assert_eq!(unsafe { libc::kill(pid, signal) }, 0, "kill {pid}");
}

/// Start the supervisor running `script` in shell mode and wait until the
/// script has written the pid under test to `pid_file`.
fn start_supervisor(script: &str, pid_file: &Path) -> Result<(Child, i32)> {
    let mut supervisor = Command::new(env!("CARGO_BIN_EXE_vela-wsl"))
        .args(["--job", "shell", &std::process::id().to_string(), script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let mut pid = None;
    let ready = wait_until(|| {
        pid = fs::read_to_string(pid_file)
            .ok()
            .and_then(|text| text.trim().parse().ok());
        pid.is_some_and(alive)
    });
    if !ready {
        let _ = supervisor.kill();
        let _ = supervisor.wait();
    }
    ensure!(ready, "被管进程未启动");
    Ok((supervisor, pid.context("缺少 pid")?))
}

fn wait_exit(supervisor: &mut Child) -> Result<i32> {
    let mut status = None;
    let exited = wait_until(|| {
        status = supervisor.try_wait().ok().flatten();
        status.is_some()
    });
    if !exited {
        let _ = supervisor.kill();
        let _ = supervisor.wait();
    }
    ensure!(exited, "supervisor 未在期限内退出");
    Ok(status.context("缺少退出状态")?.code().unwrap_or(-1))
}

#[test]
fn termination_signals_clean_up_descendants() -> Result<()> {
    for signal_number in [libc::SIGINT, libc::SIGHUP, libc::SIGQUIT] {
        let temp = tempfile::tempdir()?;
        let pid_file = temp.path().join("child.pid");
        let script = format!("sleep 120 & echo $! > '{}'; wait", pid_file.display());
        let (mut supervisor, descendant) = start_supervisor(&script, &pid_file)?;
        signal(supervisor.id() as i32, signal_number);
        let code = wait_exit(&mut supervisor);
        let cleaned = wait_until(|| !alive(descendant));
        if alive(descendant) {
            signal(descendant, libc::SIGKILL);
        }
        assert_eq!(code?, 128 + signal_number);
        assert!(cleaned, "信号 {signal_number} 后后代进程仍存活");
    }
    Ok(())
}

#[test]
fn killing_the_supervisor_kills_the_direct_child() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let pid_file = temp.path().join("child.pid");
    let script = format!("echo $$ > '{}'; sleep 120", pid_file.display());
    let (mut supervisor, child) = start_supervisor(&script, &pid_file)?;
    signal(supervisor.id() as i32, libc::SIGKILL);
    let _ = wait_exit(&mut supervisor)?;
    let cleaned = wait_until(|| !alive(child));
    if alive(child) {
        signal(child, libc::SIGKILL);
    }
    assert!(cleaned, "supervisor 被强杀后直接子进程仍存活");
    Ok(())
}

#[test]
fn descendant_that_left_the_process_group_is_cleaned_up() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let pid_file = temp.path().join("child.pid");
    let script = format!(
        "setsid sleep 120 & echo $! > '{}'; wait",
        pid_file.display()
    );
    let (mut supervisor, descendant) = start_supervisor(&script, &pid_file)?;
    signal(supervisor.id() as i32, libc::SIGTERM);
    let code = wait_exit(&mut supervisor);
    let cleaned = wait_until(|| !alive(descendant));
    if alive(descendant) {
        signal(descendant, libc::SIGKILL);
    }
    assert_eq!(code?, 128 + libc::SIGTERM);
    assert!(cleaned, "setsid 后代进程仍存活");
    Ok(())
}
