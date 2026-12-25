/// Exact line printed by `--version`. xtask searches the packaged ELF for
/// this stamp so a stale `target/wsl/vela-wsl` from an older release cannot
/// be packaged under a new label; keep the format in sync with
/// `validate_wsl_elf` in tools/xtask.
#[cfg(target_os = "linux")]
const VERSION_LINE: &str = concat!("vela-wsl ", env!("VELA_BUILD_VERSION"));

// Separate NUL-terminated stamp for binary freshness checks in xtask.
// `&str` constants in Rust are not NUL-terminated and may sit directly adjacent
// to other string literals in `.rodata` (e.g. "...beta.1called ..."), which fails
// the alphanumeric boundary check. A fixed-size `[u8]` array with a trailing `0`
// guarantees a non-alphanumeric terminator in the linked ELF.
#[cfg(target_os = "linux")]
#[used]
static VERSION_STAMP: [u8; concat!("vela-wsl ", env!("VELA_BUILD_VERSION")).len() + 1] = {
    const S: &[u8] = b"vela-wsl ";
    let v = env!("VELA_BUILD_VERSION").as_bytes();
    let mut out = [0u8; concat!("vela-wsl ", env!("VELA_BUILD_VERSION")).len() + 1];
    let mut i = 0;
    while i < S.len() {
        out[i] = S[i];
        i += 1;
    }
    let mut j = 0;
    while j < v.len() {
        out[S.len() + j] = v[j];
        j += 1;
    }
    out
};

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use vela_core::linux;
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("{VERSION_LINE}");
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
