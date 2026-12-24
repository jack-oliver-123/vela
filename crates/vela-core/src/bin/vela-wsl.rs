/// Exact line printed by `--version`. xtask searches the packaged ELF for
/// this stamp so a stale `target/wsl/vela-wsl` from an older release cannot
/// be packaged under a new label; keep the format in sync with
/// `validate_wsl_elf` in tools/xtask.
#[cfg(target_os = "linux")]
static VERSION_LINE: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| format!("vela-wsl {}", vela_core::VERSION));

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use vela_core::linux;
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("{}", *VERSION_LINE);
        return Ok(());
    }
    linux::native_path(&std::env::current_exe()?)?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let local =
        std::env::split_paths(&path).filter(|dir| dir.is_dir() && linux::native_path(dir).is_ok());
    std::env::set_var("PATH", std::env::join_paths(local)?);
    match std::env::args().nth(1).as_deref() {
        Some("--job") => std::process::exit(linux::supervise()?),
        Some("--mock-agent") => vela_core::run_mock_agent(),
        Some("--acp-fixture") => vela_core::run_fixture(),
        Some("--model-fixture") => vela_core::kernel::run_model_fixture(),
        Some("serve") => vela_core::bridge::serve(),
        Some("doctor") => {
            let home = vela_core::home()?;
            linux::native_path(&home)?;
            let git = vela_core::workspace::git(&std::env::current_dir()?, &["--version"])?;
            let dir = if home.exists() {
                &home
            } else {
                home.parent()
                    .ok_or_else(|| anyhow::anyhow!("无效数据目录"))?
            };
            let path = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes())?;
            anyhow::ensure!(
                unsafe { libc::access(path.as_ptr(), libc::R_OK | libc::W_OK | libc::X_OK) } == 0,
                "核心数据目录不可读写"
            );
            println!(
                "{}",
                serde_json::json!({"version":vela_core::VERSION,"git":git,"writable":true,"bash":std::path::Path::new("/bin/bash").is_file(),"wsl2":std::fs::read_to_string("/proc/sys/kernel/osrelease")?.to_lowercase().contains("wsl2")})
            );
            Ok(())
        }
        _ => anyhow::bail!("用法: vela-wsl --version | doctor | serve"),
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("请在 WSL2 Linux 内构建并运行 vela-wsl");
    std::process::exit(1);
}
