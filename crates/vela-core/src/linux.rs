use anyhow::{ensure, Context, Result};
use std::{
    env, fs,
    os::unix::process::CommandExt,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

pub(crate) enum Terminal {}

pub fn native_path(path: &Path) -> Result<()> {
    ensure!(
        !path.as_os_str().as_encoded_bytes().starts_with(b"//"),
        "不允许 UNC 路径"
    );
    ensure!(
        path.is_absolute() && !path.components().any(|part| part == Component::ParentDir),
        "需要 Linux 绝对路径"
    );
    let mut ancestor = path;
    while !ancestor.try_exists()? {
        ensure!(!ancestor.is_symlink(), "不能使用悬空链接");
        ancestor = ancestor.parent().context("目录不存在")?;
    }
    let real = ancestor.canonicalize()?;
    ensure!(
        !real.starts_with("/mnt") && !path.starts_with("/mnt"),
        "仅支持 Linux 原生文件系统"
    );
    let name = std::ffi::CString::new(real.as_os_str().as_encoded_bytes())?;
    let mut info = std::mem::MaybeUninit::uninit();
    if unsafe { libc::statfs(name.as_ptr(), info.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(
        matches!(
            unsafe { info.assume_init() }.f_type,
            libc::EXT4_SUPER_MAGIC
                | libc::BTRFS_SUPER_MAGIC
                | libc::XFS_SUPER_MAGIC
                | libc::TMPFS_MAGIC
        ),
        "目录不在 Linux 原生文件系统"
    );
    Ok(())
}

pub(crate) fn executable() -> Result<PathBuf> {
    let exe = env::current_exe()?;
    if exe.file_stem() == Some("vela-wsl".as_ref()) {
        return Ok(exe);
    }
    let helper =
        PathBuf::from(env::var_os("VELA_NATIVE_HELPER").context("缺少 VELA_NATIVE_HELPER")?);
    native_path(&helper)?;
    ensure!(helper.is_file(), "请先构建 vela-wsl");
    Ok(helper)
}

pub fn process_alive(pid: u32) -> bool {
    Path::new("/proc").join(pid.to_string()).exists()
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn cancel(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

pub fn supervise() -> Result<i32> {
    let mut args = env::args().skip(2);
    let mode = args.next().context("缺少运行模式")?;
    let parent: i32 = args.next().context("缺少父进程")?.parse()?;
    unsafe {
        ensure!(
            libc::signal(libc::SIGTERM, cancel as *const () as usize) != libc::SIG_ERR,
            "无法监听停止信号"
        );
        ensure!(
            libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) == 0,
            "无法托管后代进程"
        );
        ensure!(libc::getppid() == parent, "核心已退出");
    }
    let mut command = match mode.as_str() {
        "run" => Command::new(args.next().context("缺少程序")?),
        "shell" => {
            let mut shell = Command::new("/bin/bash");
            shell.args(["--noprofile", "--norc", "-c"]);
            shell
        }
        _ => anyhow::bail!("未知运行模式"),
    };
    let mut child = command.args(args).process_group(0).spawn()?;
    let group = child.id() as i32;
    let status = loop {
        if STOP.load(Ordering::Relaxed) || unsafe { libc::getppid() } != parent {
            break 143;
        }
        if let Some(status) = child.try_wait()? {
            break status.code().unwrap_or(1);
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    unsafe {
        libc::kill(-group, libc::SIGKILL);
    }
    loop {
        // Some WSL/Linux kernels omit CONFIG_PROC_CHILDREN. Reap the killed
        // process group there, but never report success with live descendants.
        let pids = match fs::read_to_string("/proc/thread-self/children") {
            Ok(pids) => pids,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                reap_without_proc_children(group)?;
                break;
            }
            Err(error) => return Err(error.into()),
        };
        if pids.trim().is_empty() {
            break;
        }
        for pid in pids.split_whitespace() {
            let pid = pid.parse()?;
            unsafe {
                libc::kill(pid, libc::SIGKILL);
                libc::waitpid(pid, std::ptr::null_mut(), 0);
            }
        }
    }
    Ok(status)
}

fn reap_without_proc_children(group: i32) -> Result<()> {
    for (pid, flags) in [(-group, 0), (-1, libc::WNOHANG)] {
        loop {
            match unsafe { libc::waitpid(pid, std::ptr::null_mut(), flags) } {
                -1 => {
                    let error = std::io::Error::last_os_error();
                    match error.raw_os_error() {
                        Some(libc::ECHILD) => break,
                        Some(libc::EINTR) => continue,
                        _ => return Err(error.into()),
                    }
                }
                0 => anyhow::bail!("内核缺少 /proc/thread-self/children，仍有进程组外的子进程"),
                _ => continue,
            }
        }
    }
    Ok(())
}
