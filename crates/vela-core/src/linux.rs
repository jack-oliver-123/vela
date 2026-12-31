use anyhow::{ensure, Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    os::unix::process::CommandExt,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicI32, Ordering},
    time::{Duration, Instant},
};

pub(crate) enum Terminal {}

impl Terminal {
    pub fn is_exited(&self) -> bool {
        match *self {}
    }
}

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

/// Termination signal that asked the supervisor to stop, or 0 while it
/// should keep running. The handler only records the signal; the main loop
/// performs the process-group cleanup, so cleanup also runs for SIGINT and
/// SIGHUP instead of the supervisor dying on the spot and leaving the
/// managed process tree behind.
static STOP_SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" fn cancel(signal: libc::c_int) {
    STOP_SIGNAL.store(signal, Ordering::Relaxed);
}

/// Signals that must go through the cleanup path rather than killing the
/// supervisor outright. SIGKILL and SIGSTOP cannot be caught; those are
/// covered as far as possible by the child's `PR_SET_PDEATHSIG` below.
const TERMINATION_SIGNALS: [libc::c_int; 4] =
    [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGQUIT];

/// How long descendant cleanup may take before it reports failure instead
/// of blocking forever on a descendant stuck in uninterruptible sleep
/// (D state), where even SIGKILL only takes effect once the kernel call
/// returns. Aliases the shared constant so callers terminating this
/// supervisor derive their grace from the same value (issue #433).
const CLEANUP_DEADLINE: Duration = crate::workspace::SUPERVISOR_CLEANUP_DEADLINE;

pub fn supervise() -> Result<i32> {
    let mut args = env::args().skip(2);
    let mode = args.next().context("缺少运行模式")?;
    let parent: i32 = args.next().context("缺少父进程")?.parse()?;
    unsafe {
        for signal in TERMINATION_SIGNALS {
            ensure!(
                libc::signal(signal, cancel as *const () as usize) != libc::SIG_ERR,
                "无法监听停止信号"
            );
        }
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
    command.args(args).process_group(0);
    // If the supervisor itself is killed (SIGKILL cannot be caught, and a
    // same-uid managed process can send it), the kernel must still take
    // the direct child down with it instead of leaving it unsupervised.
    // The parent-death signal is armed in the child before exec and the
    // parent pid is rechecked afterwards, closing the race where the
    // supervisor dies between fork and prctl. It only covers the direct
    // child: a descendant that double-forks, clears the setting, or
    // outlives a SIGSTOPped supervisor can still escape, which no
    // same-uid mechanism short of a pid namespace or seccomp with
    // no_new_privs (which would break sudo inside jobs) can prevent.
    let supervisor = unsafe { libc::getpid() };
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != supervisor {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    let group = child.id() as i32;
    let status = loop {
        let signal = STOP_SIGNAL.load(Ordering::Relaxed);
        if signal != 0 {
            break 128 + signal;
        }
        if unsafe { libc::getppid() } != parent {
            break 143;
        }
        if let Some(status) = child.try_wait()? {
            break status.code().unwrap_or(1);
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    cleanup_descendants(group, CLEANUP_DEADLINE)?;
    Ok(status)
}

/// Kill and reap every descendant, bounded by `deadline`.
///
/// Descendants are found by scanning `/proc` parent links, which also
/// catches processes that left the child's process group with `setsid`
/// and kernels without `CONFIG_PROC_CHILDREN`
/// (`/proc/thread-self/children`). Without a usable `/proc`, direct
/// children are taken from that file when present, and having no direct
/// children left is proof of completion because orphaned descendants
/// reparent to this subreaper. Never reports success while descendants
/// are known to remain, and never waits past the deadline on a
/// descendant stuck in D state.
fn cleanup_descendants(group: i32, deadline: Duration) -> Result<()> {
    let started = Instant::now();
    // Kill the whole group once, up front. Repeating it while waiting
    // would risk signalling an unrelated group that reused the id after
    // the original group emptied; later rounds kill the individual
    // descendant pids found by each fresh scan instead.
    unsafe {
        libc::kill(-group, libc::SIGKILL);
    }
    let supervisor = unsafe { libc::getpid() };
    loop {
        let no_direct_children = reap_direct_children();
        let remaining = match descendants_of(supervisor) {
            Some(descendants) => descendants,
            None => match direct_children_file() {
                Some(children) => children,
                None if no_direct_children => BTreeSet::new(),
                None => BTreeSet::from([group]),
            },
        };
        if remaining.is_empty() {
            return Ok(());
        }
        for pid in &remaining {
            unsafe {
                libc::kill(*pid, libc::SIGKILL);
            }
        }
        if started.elapsed() >= deadline {
            anyhow::bail!(
                "清理后代进程超时，仍有进程未退出：{}",
                remaining
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Reap exited direct children without blocking. Returns whether the
/// supervisor has no direct children left at all.
fn reap_direct_children() -> bool {
    loop {
        match unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) } {
            -1 => {
                return std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD);
            }
            0 => return false,
            _ => continue,
        }
    }
}

/// Direct children from `/proc/thread-self/children`, when the kernel
/// provides it.
fn direct_children_file() -> Option<BTreeSet<i32>> {
    let pids = fs::read_to_string("/proc/thread-self/children").ok()?;
    Some(
        pids.split_whitespace()
            .filter_map(|pid| pid.parse().ok())
            .collect(),
    )
}

/// All descendants of `root` by `/proc` parent links, or `None` when
/// `/proc` cannot be scanned at all. Individual entries that vanish or
/// are unreadable mid-scan are skipped; a descendant hidden that way is
/// still reached through its ancestors or reparenting on a later round.
fn descendants_of(root: i32) -> Option<BTreeSet<i32>> {
    let entries = fs::read_dir("/proc").ok()?;
    let mut children: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<i32>().ok())
        else {
            continue;
        };
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        if let Some(ppid) = stat_ppid(&stat) {
            children.entry(ppid).or_default().push(pid);
        }
    }
    Some(descendants_from(&children, root))
}

fn descendants_from(children: &BTreeMap<i32, Vec<i32>>, root: i32) -> BTreeSet<i32> {
    let mut found = BTreeSet::new();
    let mut pending = vec![root];
    while let Some(pid) = pending.pop() {
        for child in children.get(&pid).into_iter().flatten() {
            if found.insert(*child) {
                pending.push(*child);
            }
        }
    }
    found
}

/// Parent pid from a `/proc/<pid>/stat` line. The command name in
/// parentheses may itself contain spaces and parentheses, so fields are
/// read after the last closing parenthesis: state, then ppid.
fn stat_ppid(stat: &str) -> Option<i32> {
    let fields = stat.rsplit_once(')')?.1;
    fields.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_ppid_reads_past_command_names_with_parens_and_spaces() {
        assert_eq!(stat_ppid("42 (sleep) S 7 42 42 0 -1"), Some(7));
        assert_eq!(stat_ppid("42 (weird ) name) R 7 42 42 0 -1"), Some(7));
        assert_eq!(stat_ppid("42 sleep S 7"), None);
        assert_eq!(stat_ppid("42 (sleep) S"), None);
    }

    #[test]
    fn descendants_from_walks_the_whole_tree_once() {
        let children = BTreeMap::from([
            (1, vec![2, 3]),
            (2, vec![4]),
            (3, vec![4, 5]),
            (9, vec![10]),
        ]);
        assert_eq!(descendants_from(&children, 1), BTreeSet::from([2, 3, 4, 5]));
        assert_eq!(descendants_from(&children, 9), BTreeSet::from([10]));
        assert!(descendants_from(&children, 42).is_empty());
    }
}
