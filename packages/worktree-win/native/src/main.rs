use std::os::windows::{io::AsRawHandle, process::CommandExt};
use std::process::{self, Command};
use std::time::{SystemTime, UNIX_EPOCH};
use vela_native::{delete_credential, read_credential, write_credential};
#[cfg(feature = "webview")]
use webview2_com::Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString;
use windows::core::BOOL;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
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

#[cfg(feature = "webview")]
fn webview_version() -> Result<String> {
    let mut version = windows::core::PWSTR::null();
    unsafe { GetAvailableCoreWebView2BrowserVersionString(None, &mut version)? };
    Ok(webview2_com::take_pwstr(version))
}

fn doctor() -> i32 {
    let build = windows_version::OsVersion::current().build;
    let checks = [
        (
            "Windows 11",
            if build >= 22000 {
                Ok(build.to_string())
            } else {
                Err("requires build 22000+".into())
            },
        ),
        #[cfg(feature = "webview")]
        ("WebView2", webview_version()),
        (
            "Credential Manager",
            credential_probe().map(|_| "read/write/delete".into()),
        ),
        ("Job Object", join_job().map(|_| "kill-on-close".into())),
    ];
    let mut code = 0;
    for (name, result) in checks {
        match result {
            Ok(detail) => println!("{name}: OK ({detail})"),
            Err(error) => {
                println!("{name}: FAILED ({error})");
                code = 1;
            }
        }
    }
    code
}

fn main() -> Result<()> {
    let code = match std::env::args().nth(1).as_deref() {
        Some("doctor") => doctor(),
        Some("run") => run(false)?,
        Some("shell") => run(true)?,
        _ => return Err("expected doctor, run or shell".into()),
    };
    process::exit(code);
}
