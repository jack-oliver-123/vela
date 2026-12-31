use std::io::{self, BufRead, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::{
    io::{AsRawHandle, FromRawHandle},
    process::CommandExt,
};
use std::path::Path;
use std::process::{self, Command};
use std::time::{SystemTime, UNIX_EPOCH};
use vela_native::{delete_credential, read_credential, write_credential};
use windows::core::BOOL;
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows::Win32::System::Console::{
    ClosePseudoConsole, CreatePseudoConsole, ResizePseudoConsole, COORD, HPCON,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, UpdateProcThreadAttribute, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};
use windows::Win32::System::{JobObjects::*, Threading::*};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn join_job() -> Result<()> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    unsafe {
        let job = CreateJobObjectW(None, None)?;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            size_of_val(&limits) as u32,
        )?;
        AssignProcessToJobObject(job, GetCurrentProcess())?;
        let mut bound = BOOL::default();
        IsProcessInJob(GetCurrentProcess(), Some(job), &mut bound)?;
        if !bound.as_bool() {
            return Err("Job Object binding failed".into());
        }
    }
    Ok(())
}

fn run(shell: bool) -> Result<i32> {
    let mut args = std::env::args_os().skip(2);
    let pid = args
        .next()
        .ok_or("missing parent")?
        .to_string_lossy()
        .parse()?;
    let parent = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid)? };
    join_job()?;
    let program = args.next().ok_or("missing command")?;
    let mut command = if shell {
        let mut cmd = Command::new(
            std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("missing SystemRoot")?)
                .join("System32")
                .join("cmd.exe"),
        );
        cmd.args(["/d", "/s", "/c"]).raw_arg(format!(
            "\"chcp 65001 >nul & {}\"",
            program.to_string_lossy()
        ));
        cmd
    } else {
        let mut cmd = Command::new(program);
        cmd.args(args);
        cmd
    };
    let mut child = command.creation_flags(CREATE_NO_WINDOW.0).spawn()?;
    let handles = [HANDLE(child.as_raw_handle()), parent];
    if unsafe { WaitForMultipleObjects(&handles, false, INFINITE) } != WAIT_OBJECT_0 {
        return Err("daemon stopped or process wait failed".into());
    }
    Ok(child.wait()?.code().unwrap_or(1))
}

/// resize 确认帧（经 stderr 回 core，stdout 是终端原始输出不能混入
/// 控制帧）：成功 `{"resize_ack":<id>,"ok":true}`，失败带 error。
/// 无 id 的旧请求不回帧。core 收到成功确认后才改 parser 尺寸
/// （issue #327）。
fn resize_ack_line(id: Option<u64>, error: Option<&str>) -> Option<String> {
    let id = id?;
    Some(match error {
        None => serde_json::json!({"resize_ack": id, "ok": true}).to_string(),
        Some(error) => {
            serde_json::json!({"resize_ack": id, "ok": false, "error": error}).to_string()
        }
    })
}

fn send_resize_ack(id: Option<u64>, error: Option<&str>) {
    if let Some(line) = resize_ack_line(id, error) {
        let mut stderr = io::stderr().lock();
        let _ = writeln!(stderr, "{line}");
        let _ = stderr.flush();
    }
}

fn terminal() -> Result<i32> {
    enum Message {
        Data(Vec<u8>),
        Resize(u64, u64, Option<u64>),
    }
    let mut args = std::env::args_os().skip(2);
    let pid = args
        .next()
        .ok_or("missing parent")?
        .to_string_lossy()
        .parse()?;
    let cwd = args.next().ok_or("missing cwd")?;
    let rows = args
        .next()
        .ok_or("missing rows")?
        .to_string_lossy()
        .parse::<u16>()?;
    let cols = args
        .next()
        .ok_or("missing cols")?
        .to_string_lossy()
        .parse::<u16>()?;
    let parent = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid)? };
    join_job()?;
    let mut input_read = HANDLE::default();
    let mut input_write = HANDLE::default();
    let mut output_read = HANDLE::default();
    let mut output_write = HANDLE::default();
    unsafe {
        CreatePipe(&mut input_read, &mut input_write, None, 0)?;
        CreatePipe(&mut output_read, &mut output_write, None, 0)?;
    }
    let console = unsafe {
        CreatePseudoConsole(
            COORD {
                X: cols as i16,
                Y: rows as i16,
            },
            input_read,
            output_write,
            0,
        )?
    };
    unsafe {
        let _ = CloseHandle(input_read);
        let _ = CloseHandle(output_write);
    }
    let mut size = 0usize;
    unsafe {
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
    }
    let mut attributes = vec![0usize; size.div_ceil(size_of::<usize>())];
    let list = LPPROC_THREAD_ATTRIBUTE_LIST(attributes.as_mut_ptr().cast());
    unsafe {
        InitializeProcThreadAttributeList(Some(list), 1, None, &mut size)?;
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            Some(console.0 as *const _),
            size_of::<HPCON>(),
            None,
            None,
        )?;
    }
    let shell = Path::new(&std::env::var_os("SystemRoot").ok_or("missing SystemRoot")?)
        .join("System32")
        .join("cmd.exe");
    let mut command: Vec<u16> = format!("\"{}\" /d /q /k chcp 65001>nul", shell.to_string_lossy())
        .encode_utf16()
        .chain([0])
        .collect();
    let mut executable: Vec<u16> = shell.as_os_str().encode_wide().chain([0]).collect();
    let mut environment = std::env::vars_os()
        .filter(|(key, _)| !key.is_empty())
        .map(|(key, value)| {
            let mut entry = key.encode_wide().collect::<Vec<_>>();
            entry.push('=' as u16);
            entry.extend(value.encode_wide());
            entry.push(0);
            entry
        })
        .collect::<Vec<_>>();
    environment.sort_by_key(|entry| {
        let key = entry
            .iter()
            .position(|c| *c == '=' as u16)
            .unwrap_or(entry.len());
        entry[..key]
            .iter()
            .map(|c| {
                char::from_u32(*c as u32)
                    .unwrap_or('\0')
                    .to_ascii_uppercase()
            })
            .collect::<String>()
    });
    let mut environment_block = environment.concat();
    environment_block.push(0);
    let cwd: Vec<u16> = Path::new(&cwd)
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
    startup.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
    startup.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
    startup.lpAttributeList = list;
    let mut process = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            windows::core::PCWSTR(executable.as_mut_ptr()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            Some(environment_block.as_ptr().cast()),
            windows::core::PCWSTR(cwd.as_ptr()),
            &startup.StartupInfo,
            &mut process,
        )?;
        let _ = CloseHandle(process.hThread);
    }
    println!(
        "{}",
        serde_json::json!({"pid":process.dwProcessId,"parent":parent.0 as usize})
    );
    io::stdout().flush()?;
    let mut reader = unsafe { std::fs::File::from_raw_handle(output_read.0 as _) };
    let mut writer = unsafe { std::fs::File::from_raw_handle(input_write.0 as _) };
    let reader = std::thread::spawn(move || -> std::io::Result<()> {
        let mut stdout = io::stdout().lock();
        let mut buffer = [0u8; 8192];
        loop {
            let count = std::io::Read::read(&mut reader, &mut buffer)?;
            if count == 0 {
                break;
            }
            stdout.write_all(&buffer[..count])?;
            stdout.flush()?;
        }
        Ok(())
    });
    let (sender, receiver) = std::sync::mpsc::channel::<Message>();
    std::thread::spawn(move || {
        for line in io::stdin()
            .lock()
            .lines()
            .map_while(std::result::Result::ok)
        {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Ok(message) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if message["resize"] == true {
                // 不在此截断尺寸：越界值也要送到主循环回错误确认，
                // 不能静默丢弃让 core 等到超时（issue #327）。
                let rows = message["rows"].as_u64().unwrap_or_default();
                let cols = message["cols"].as_u64().unwrap_or_default();
                let id = message["id"].as_u64();
                if sender.send(Message::Resize(rows, cols, id)).is_err() {
                    break;
                }
                continue;
            }
            let Ok(bytes) = base64::Engine::decode(
                &base64::engine::general_purpose::STANDARD,
                message["data"].as_str().unwrap_or_default(),
            ) else {
                continue;
            };
            if sender.send(Message::Data(bytes)).is_err() {
                break;
            }
        }
    });
    loop {
        if unsafe { WaitForSingleObject(process.hProcess, 0) } == WAIT_OBJECT_0 {
            break;
        }
        if unsafe { WaitForSingleObject(parent, 0) } == WAIT_OBJECT_0 {
            let _ = unsafe { TerminateProcess(process.hProcess, 1) };
            break;
        }
        match receiver.recv_timeout(std::time::Duration::from_millis(30)) {
            Ok(Message::Data(bytes)) => {
                writer.write_all(&bytes)?;
                writer.flush()?;
            }
            Ok(Message::Resize(rows, cols, id)) => {
                // resize 失败只回错误确认、绝不退出进程：此前 `?`
                // 直接返回会连带 job kill-on-close 杀掉整个 shell，
                // 而 core 已假成功（issue #327）。
                if !(2..=500).contains(&rows) || !(2..=500).contains(&cols) {
                    send_resize_ack(id, Some("终端尺寸无效"));
                    continue;
                }
                let resized = unsafe {
                    ResizePseudoConsole(
                        console,
                        COORD {
                            X: cols as i16,
                            Y: rows as i16,
                        },
                    )
                };
                match resized {
                    Ok(()) => send_resize_ack(id, None),
                    Err(error) => send_resize_ack(id, Some(&format!("终端尺寸调整失败：{error}"))),
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                let _ = unsafe { TerminateProcess(process.hProcess, 1) };
                break;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    let mut code = 1u32;
    unsafe { GetExitCodeProcess(process.hProcess, &mut code)? };
    drop(writer);
    unsafe {
        ClosePseudoConsole(console);
        let _ = CloseHandle(process.hProcess);
        let _ = CloseHandle(parent);
        DeleteProcThreadAttributeList(list);
    }
    reader.join().map_err(|_| "reader panicked")??;
    Ok(code as i32)
}

fn credential_probe() -> Result<()> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let key = format!("doctor-{}-{nonce}", process::id());
    let value = "本机凭据检查".as_bytes();
    write_credential(&key, value)?;
    let read = read_credential(&key);
    delete_credential(&key)?;
    if read? != value {
        return Err("credential mismatch".into());
    }
    Ok(())
}

enum DoctorOutcome {
    Passed(String),
    Failed(String),
    Skipped(&'static str),
}

impl From<CheckResult> for DoctorOutcome {
    fn from(result: CheckResult) -> Self {
        match result {
            Ok(detail) => Self::Passed(detail),
            Err(error) => Self::Failed(error.to_string()),
        }
    }
}

fn doctor_line(name: &str, outcome: &DoctorOutcome) -> String {
    match outcome {
        DoctorOutcome::Passed(detail) => format!("{name}: OK ({detail})"),
        DoctorOutcome::Failed(error) => format!("{name}: FAILED ({error})"),
        DoctorOutcome::Skipped(reason) => format!("{name}: SKIPPED ({reason})"),
    }
}

// `isolated` is the packaged-smoke mode: WSL and the Claude/Codex login
// probes read the host's real distributions and personal logins (Claude
// even ignores VELA_HOME), so a hermetic smoke must skip them outright
// instead of reporting whatever the host happens to have. A plain
// `doctor` keeps running every real check.
fn doctor(isolated: bool) -> i32 {
    let build = windows_version::OsVersion::current().build;
    if let Err(error) = join_job() {
        println!("Job Object: FAILED ({error})");
        return 1;
    }
    let (acp, mcp) = profile_checks();
    let host_check = |run: fn() -> CheckResult| {
        if isolated {
            DoctorOutcome::Skipped("isolated smoke")
        } else {
            run().into()
        }
    };
    let checks = [
        (
            "Windows 11",
            if build >= 22000 {
                Ok(build.to_string())
            } else {
                Err("requires build 22000+".into())
            }
            .into(),
        ),
        (
            "Credential Manager",
            credential_probe()
                .map(|_| "read/write/delete".into())
                .into(),
        ),
        ("Job Object", Ok("kill-on-close".into()).into()),
        ("WSL2", host_check(wsl_check)),
        ("ACP profiles", acp.into()),
        ("MCP profiles", mcp.into()),
        ("MCP runtimes", mcp_runtimes().into()),
        ("Claude login", host_check(|| auth_status(false))),
        ("Codex login", host_check(|| auth_status(true))),
    ];
    let mut code = 0;
    for (name, outcome) in checks {
        if matches!(outcome, DoctorOutcome::Failed(_)) {
            code = 1;
        }
        println!("{}", doctor_line(name, &outcome));
    }
    code
}

type CheckResult = std::result::Result<String, Box<dyn std::error::Error>>;

fn wsl_check() -> CheckResult {
    let output = Command::new(desktop_executable()?)
        .arg("--wsl-doctor")
        .output()?;
    if !output.status.success() {
        return Err(check_err(
            String::from_utf8_lossy(&output.stderr)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        ));
    }
    Ok(String::from_utf8(output.stdout)?
        .lines()
        .collect::<Vec<_>>()
        .join("; "))
}

fn profile_checks() -> (CheckResult, CheckResult) {
    let Ok(exe) = desktop_executable() else {
        return (
            Err(check_err("找不到桌面程序")),
            Err(check_err("找不到桌面程序")),
        );
    };
    let mut command = Command::new(exe);
    command.arg("--doctor-json");
    if let Ok(vela_home) = std::env::var("VELA_HOME") {
        command.env("VELA_HOME", vela_home);
    }
    let Ok(output) = command.output() else {
        return (
            Err(check_err("无法读取 profile 数据库")),
            Err(check_err("无法读取 profile 数据库")),
        );
    };
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return (Err(check_err(error.clone())), Err(check_err(error)));
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else {
        return (
            Err(check_err("profile 输出无效")),
            Err(check_err("profile 输出无效")),
        );
    };
    let describe = |key: &str| -> CheckResult {
        let status = value[key]["status"].as_str().unwrap_or("unknown");
        let detail = format!("{status} {}", value[key]["profiles"]);
        match status {
            "verified" => Ok(detail),
            _ => Err(check_err(detail)),
        }
    };
    (describe("acp"), describe("mcp"))
}

fn desktop_executable() -> Result<std::path::PathBuf> {
    let current = std::env::current_exe()?;
    let directory = current
        .parent()
        .ok_or("desktop executable directory unavailable")?;
    let names: &[&str] = if std::env::var_os("VELA_HOME")
        .map(|value| value.to_string_lossy().contains(".vela-preview"))
        .unwrap_or(false)
    {
        &[
            "Vela-Preview.exe",
            "Vela.exe",
            "vela.exe",
            "vela-desktop.exe",
        ]
    } else {
        &["Vela.exe", "vela.exe", "vela-desktop.exe"]
    };
    for name in names {
        let candidate = directory.join(name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err("desktop executable not found next to vela-native.exe".into())
}

fn mcp_runtimes() -> CheckResult {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let has = |name: &str| std::env::split_paths(&path).any(|path| path.join(name).is_file());
    let uvx = has("uvx.exe");
    let npx = has("npx.exe") || has("npx.cmd");
    if !uvx || !npx {
        return Err(check_err(format!("PATH uvx={uvx} npx={npx}")));
    }
    Ok(format!("uvx={uvx} npx={npx}"))
}

fn check_err(message: impl Into<String>) -> Box<dyn std::error::Error> {
    Box::new(std::io::Error::other(message.into()))
}

/// Retained bytes per stream from a login-status probe. Output past the
/// cap is still drained (so the CLI never blocks on a full pipe) but
/// discarded; the login verdict only needs the head of the output.
const AUTH_OUTPUT_CAP: usize = 1024 * 1024;

/// Chunks the reader threads may queue ahead of the collector. The queue
/// must be bounded, not just the retained output: with an unbounded
/// channel a CLI writing faster than the collector consumes piles up
/// queued chunks without limit, so the retention cap alone never bounded
/// memory. At 8 KiB per chunk this caps queued output at 256 KiB (plus
/// one in-hand chunk per reader thread blocked on a full queue), and the
/// backpressure reaches the CLI through its pipe instead.
const AUTH_QUEUE_CHUNKS: usize = 32;

struct AuthOutput {
    status: std::process::ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    truncated: bool,
}

enum AuthCollectError {
    Timeout,
    Io(io::Error),
}

/// Wait for a login-status probe while concurrently draining both pipes.
///
/// The previous shape only polled `try_wait` and then called the unbounded
/// `wait_with_output`: a CLI writing more than the pipe buffer blocked on
/// its write end and was misreported as a timeout, and a descendant
/// inheriting the pipe write ends kept `wait_with_output` from ever seeing
/// EOF after the CLI itself had exited. Here reader threads forward chunks
/// as they arrive through a bounded queue (`AUTH_QUEUE_CHUNKS`), so a CLI
/// out-writing the collector is throttled by backpressure instead of
/// queueing output in memory without limit; the probe gets `timeout` to
/// exit (then it is killed and reaped within a bounded wait), and after
/// it exits collection continues
/// only for `drain_grace` more — a descendant still holding a pipe cannot
/// hang the check, and the verdict uses the output already received.
/// Reader threads are never joined; one left blocked on a descendant-held
/// pipe ends when that pipe closes or the doctor process exits (the probe
/// already runs inside doctor's kill-on-close Job Object).
fn collect_auth_output(
    child: &mut std::process::Child,
    timeout: std::time::Duration,
    drain_grace: std::time::Duration,
) -> std::result::Result<AuthOutput, AuthCollectError> {
    use std::io::Read;
    use std::sync::mpsc;
    use std::time::Instant;

    let (sender, receiver) = mpsc::sync_channel::<(bool, Vec<u8>)>(AUTH_QUEUE_CHUNKS);
    let pipes: [(bool, Option<Box<dyn Read + Send>>); 2] = [
        (
            true,
            child
                .stdout
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        ),
        (
            false,
            child
                .stderr
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        ),
    ];
    for (is_stdout, pipe) in pipes {
        let Some(mut pipe) = pipe else { continue };
        let sender = sender.clone();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => {
                        if sender.send((is_stdout, buffer[..count].to_vec())).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
    drop(sender);

    let deadline = Instant::now() + timeout;
    let mut status = None;
    let mut drain_deadline = None;
    let mut readers_done = false;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut truncated = false;
    loop {
        if status.is_none() {
            match child.try_wait().map_err(AuthCollectError::Io)? {
                Some(exited) => {
                    status = Some(exited);
                    drain_deadline = Some(Instant::now() + drain_grace);
                }
                None if Instant::now() >= deadline => {
                    let _ = child.kill();
                    // Bounded reap: TerminateProcess normally settles this
                    // at once, but never wait without a deadline.
                    let reap_deadline = Instant::now() + std::time::Duration::from_secs(2);
                    while child.try_wait().map_err(AuthCollectError::Io)?.is_none()
                        && Instant::now() < reap_deadline
                    {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    return Err(AuthCollectError::Timeout);
                }
                None => {}
            }
        }
        if let Some(exited) = status {
            if readers_done || drain_deadline.is_some_and(|limit| Instant::now() >= limit) {
                return Ok(AuthOutput {
                    status: exited,
                    stdout,
                    stderr,
                    truncated,
                });
            }
        }
        match receiver.recv_timeout(std::time::Duration::from_millis(20)) {
            Ok((is_stdout, chunk)) => {
                let retained = if is_stdout { &mut stdout } else { &mut stderr };
                let room = AUTH_OUTPUT_CAP.saturating_sub(retained.len());
                if chunk.len() > room {
                    truncated = true;
                }
                retained.extend_from_slice(&chunk[..room.min(chunk.len())]);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => readers_done = true,
        }
    }
}

fn auth_status(codex: bool) -> CheckResult {
    use std::{path::PathBuf, process::Stdio, time::Duration};
    let user = PathBuf::from(std::env::var_os("USERPROFILE").ok_or("缺少 USERPROFILE")?);
    let home = std::env::var_os("VELA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| user.join(".vela"));
    let program = if codex {
        std::env::var_os("VELA_CODEX_ACP_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Tools\vela-codex"))
            .join(
                r"node_modules\@openai\codex-win32-x64\vendor\x86_64-pc-windows-msvc\bin\codex.exe",
            )
    } else {
        std::env::var_os("VELA_CLAUDE_ACP_DIR")
            .map(PathBuf::from)
            .into_iter()
            .chain([
                user.join(r".vela\acp\claude"),
                PathBuf::from(r"C:\Tools\vela-claude"),
            ])
            .map(|root| {
                root.join(r"node_modules\@anthropic-ai\claude-agent-sdk-win32-x64\claude.exe")
            })
            .find(|path| path.is_absolute() && path.is_file())
            .ok_or("Claude ACP CLI 未配置")?
    };
    if !program.is_absolute() || !program.is_file() {
        return Err(check_err("ACP CLI 未配置"));
    }
    let mut command = Command::new(&program);
    // Third-party CLI: do not hand it the desktop process environment
    // (API keys/tokens) by inheritance. Keep only OS/profile/proxy basics
    // its stored-login check needs; explicit values below still apply.
    // Mirrors the whitelist in vela-core workspace::sanitize_child_env.
    let kept: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os()
        .filter(|(name, _)| {
            name.to_str().is_some_and(|name| {
                name.to_ascii_uppercase().starts_with("LC_")
                    || [
                        "PATH",
                        "PATHEXT",
                        "SystemRoot",
                        "WINDIR",
                        "COMSPEC",
                        "HOME",
                        "USERPROFILE",
                        "HOMEDRIVE",
                        "HOMEPATH",
                        "APPDATA",
                        "LOCALAPPDATA",
                        "PROGRAMDATA",
                        "TEMP",
                        "TMP",
                        "LANG",
                        "TZ",
                        "HTTP_PROXY",
                        "HTTPS_PROXY",
                        "ALL_PROXY",
                        "NO_PROXY",
                        "SSL_CERT_FILE",
                        "NODE_EXTRA_CA_CERTS",
                        "CLAUDE_CONFIG_DIR",
                    ]
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(name))
            })
        })
        .collect();
    command.env_clear();
    command.envs(kept);
    if codex {
        let isolated = home.join("codex-home");
        if !isolated.is_dir() {
            return Err(check_err("Codex ACP 独立目录尚未初始化"));
        }
        command
            .env("CODEX_HOME", std::path::absolute(isolated)?)
            .args(["login", "status"]);
    } else {
        command.args(["auth", "status"]);
    }
    let mut child = command
        .current_dir(program.parent().ok_or("缺少程序目录")?)
        .env("LANG", "C.UTF-8")
        .env("LC_ALL", "C.UTF-8")
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let output =
        match collect_auth_output(&mut child, Duration::from_secs(8), Duration::from_secs(2)) {
            Ok(output) => output,
            Err(AuthCollectError::Timeout) => return Err(check_err("登录态检查超时")),
            Err(AuthCollectError::Io(error)) => return Err(Box::new(error)),
        };
    let logged_in = output.status.success()
        && if codex {
            [&output.stdout, &output.stderr].iter().any(|bytes| {
                String::from_utf8_lossy(bytes)
                    .lines()
                    .any(|line| line.trim().to_ascii_lowercase().starts_with("logged in"))
            })
        } else {
            serde_json::from_slice::<serde_json::Value>(&output.stdout)
                .is_ok_and(|value| value["loggedIn"] == true)
        };
    if logged_in {
        Ok("logged_in".into())
    } else if output.truncated {
        Err(check_err(
            "未确认登录，请检查该 ACP 使用的账号（登录态输出超限已截断）",
        ))
    } else {
        Err(check_err("未确认登录，请检查该 ACP 使用的账号"))
    }
}

fn main() -> Result<()> {
    let code = match std::env::args().nth(1).as_deref() {
        Some("doctor") => match std::env::args().nth(2).as_deref() {
            None => doctor(false),
            Some("--isolated") => doctor(true),
            Some(other) => return Err(format!("unknown doctor option: {other}").into()),
        },
        Some("run") => run(false)?,
        Some("shell") => run(true)?,
        Some("terminal") => terminal()?,
        _ => return Err("expected doctor, run, shell or terminal".into()),
    };
    process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_ack_frames_carry_id_and_error() {
        let success: serde_json::Value =
            serde_json::from_str(&resize_ack_line(Some(7), None).unwrap()).unwrap();
        assert_eq!(success["resize_ack"], 7);
        assert_eq!(success["ok"], true);
        let failure: serde_json::Value =
            serde_json::from_str(&resize_ack_line(Some(8), Some("boom")).unwrap()).unwrap();
        assert_eq!(failure["resize_ack"], 8);
        assert_eq!(failure["ok"], false);
        assert_eq!(failure["error"], "boom");
        assert!(resize_ack_line(None, None).is_none());
    }

    #[test]
    fn isolated_skips_are_labelled_not_failures() {
        let skipped = DoctorOutcome::Skipped("isolated smoke");
        assert_eq!(
            doctor_line("WSL2", &skipped),
            "WSL2: SKIPPED (isolated smoke)"
        );
        assert!(!matches!(skipped, DoctorOutcome::Failed(_)));
        assert_eq!(
            doctor_line("Claude login", &DoctorOutcome::Passed("logged_in".into())),
            "Claude login: OK (logged_in)"
        );
    }

    fn spawn_probe(script: &str) -> std::process::Child {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        let mut command = Command::new("cmd.exe");
        command
            .args(["/d", "/s", "/c"])
            .raw_arg(format!("\"{script}\""))
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.spawn().expect("spawn cmd probe")
    }

    #[test]
    fn auth_output_drains_past_the_pipe_buffer() {
        // ~800 KiB of stdout: far past any pipe buffer, so a collector
        // that only polls try_wait would block the writer and time out.
        let mut child = spawn_probe(
            "for /L %i in (1,1,20000) do @echo 0123456789012345678901234567890123456789",
        );
        let output = collect_auth_output(
            &mut child,
            std::time::Duration::from_secs(30),
            std::time::Duration::from_secs(2),
        );
        let Ok(output) = output else {
            panic!("large output not collected");
        };
        assert!(output.status.success());
        assert!(output.stdout.len() > 500_000, "{}", output.stdout.len());
        assert!(!output.truncated);
    }

    #[test]
    fn auth_output_caps_both_streams_past_the_retention_limit() {
        // ~1.26 MiB per stream (30000 lines of 40 chars + CRLF), past the
        // 1 MiB retention cap on both pipes at once: collection must keep
        // draining through the bounded queue (a writer blocked on a full
        // pipe or a full queue would stall into the timeout), retain
        // exactly the cap per stream, and report truncation.
        let mut child = spawn_probe(
            "for /L %i in (1,1,30000) do @(echo 0123456789012345678901234567890123456789 & echo 0123456789012345678901234567890123456789 1>&2)",
        );
        let output = collect_auth_output(
            &mut child,
            std::time::Duration::from_secs(60),
            std::time::Duration::from_secs(2),
        );
        let Ok(output) = output else {
            panic!("over-cap output not collected");
        };
        assert!(output.status.success());
        assert_eq!(output.stdout.len(), AUTH_OUTPUT_CAP);
        assert_eq!(output.stderr.len(), AUTH_OUTPUT_CAP);
        assert!(output.truncated);
    }

    #[test]
    fn auth_output_does_not_hang_on_descendant_holding_a_pipe() {
        // The probe exits at once, but the background ping inherits the
        // stderr pipe write end for ~9 seconds; collection must settle
        // within the drain grace using the output already received.
        let mut child = spawn_probe("start /b ping -n 10 127.0.0.1 >nul & echo logged in");
        let started = std::time::Instant::now();
        let output = collect_auth_output(
            &mut child,
            std::time::Duration::from_secs(30),
            std::time::Duration::from_millis(300),
        );
        let Ok(output) = output else {
            panic!("descendant-held pipe not collected");
        };
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("logged in"));
    }

    #[test]
    fn auth_output_times_out_and_kills_a_stuck_probe() {
        let mut child = spawn_probe("ping -n 30 127.0.0.1");
        let started = std::time::Instant::now();
        let result = collect_auth_output(
            &mut child,
            std::time::Duration::from_millis(300),
            std::time::Duration::from_millis(300),
        );
        assert!(matches!(result, Err(AuthCollectError::Timeout)));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
}
