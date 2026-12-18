use super::*;
use std::{
    env,
    net::Ipv4Addr,
    process::{Child, Command, Stdio},
    sync::mpsc,
};

pub fn distributions() -> Result<Vec<String>> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let lxss = match user.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Lxss") {
        Ok(key) => key,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            bail!("WSL 未安装或无法枚举发行版")
        }
        Err(error) => return Err(error).context("无法读取 WSL 发行版列表"),
    };
    let mut names = Vec::new();
    for key in lxss.enum_keys() {
        let key = key?;
        if uuid::Uuid::parse_str(&key).is_err() {
            continue;
        }
        let name: String = lxss.open_subkey(key)?.get_value("DistributionName")?;
        if !name.is_empty() && !name.starts_with("docker-desktop") {
            names.push(name);
        }
    }
    names.sort();
    names.dedup();
    Ok(names)
}

fn wsl(distro: &str) -> Result<Command> {
    ensure!(
        !distro.is_empty() && !distro.starts_with('-'),
        "无效 WSL 发行版"
    );
    let mut command = crate::workspace::job(&env::current_dir()?, "run")?;
    command.env("WSL_UTF8", "1").arg(
        PathBuf::from(env::var_os("SystemRoot").context("缺少 SystemRoot")?)
            .join("System32/wsl.exe"),
    );
    command.args(["--distribution", distro]);
    Ok(command)
}

fn launch(distro: &str, action: &str) -> Result<Command> {
    let mut command = wsl(distro)?;
    command.args(["--cd", "~", "--exec", "/usr/bin/env"]);
    if let Ok(home) = env::var("VELA_WSL_HOME") {
        ensure!(home.starts_with('/'), "需要 WSL 数据目录绝对路径");
        command.arg(format!("VELA_HOME={home}"));
    }
    let binary = env::var("VELA_WSL_CORE").unwrap_or_else(|_| "./.local/bin/vela-wsl".into());
    ensure!(
        binary.starts_with('/') || binary == "./.local/bin/vela-wsl",
        "需要 WSL 核心绝对路径"
    );
    command.args([&binary, action]);
    Ok(command)
}

fn doctor_failure(stdout: &[u8], stderr: &[u8]) -> String {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    if stdout.contains("Wsl/E_ACCESSDENIED") || stderr.contains("Wsl/E_ACCESSDENIED") {
        return "Windows 拒绝启动 WSL（Wsl/E_ACCESSDENIED），请检查 Vela 和 vela-native.exe 是否以低完整性级别运行".into();
    }
    let detail = format!("{stderr}\n{stdout}");
    format!(
        "无法运行核心，请检查 ~/.local/bin/vela-wsl、Git 和目录权限。{}",
        detail.trim()
    )
}

#[derive(Debug)]
pub struct MissingCore;

impl std::fmt::Display for MissingCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("未找到 ~/.local/bin/vela-wsl，可从当前 Vela 安装包安装")
    }
}

fn missing_core(code: Option<i32>, stderr: &[u8], custom: bool) -> bool {
    !custom
        && code == Some(127)
        && String::from_utf8_lossy(stderr).contains("./.local/bin/vela-wsl")
}

const INSTALL: &str = r#"set -eu
dir="$HOME/.local/bin"
mkdir -p "$dir"
tmp=$(mktemp "$dir/.vela-wsl.XXXXXX")
trap 'rm -f "$tmp"' EXIT
install -m755 ./vela-wsl "$tmp"
ln -T "$tmp" "$dir/vela-wsl"
"#;

pub fn install_core(distro: &str) -> Result<()> {
    ensure!(
        env::var_os("VELA_WSL_CORE").is_none(),
        "已指定自定义 WSL 核心"
    );
    let source = env::current_exe()?.with_file_name("vela-wsl");
    ensure!(
        source.is_file(),
        "请使用包含 Linux 核心 vela-wsl 的完整发布包"
    );
    let output = wsl(distro)?
        .arg("--cd")
        .arg(source.parent().context("找不到安装目录")?)
        .args(["--exec", "/bin/sh", "-c", INSTALL])
        .output()?;
    ensure!(
        output.status.success(),
        "安装失败，未覆盖已有核心：{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

pub fn doctor(distro: &str) -> Result<Value> {
    let output = launch(distro, "doctor")?.output()?;
    if !output.status.success() {
        if missing_core(
            output.status.code(),
            &output.stderr,
            env::var_os("VELA_WSL_CORE").is_some(),
        ) {
            return Err(anyhow::Error::msg(MissingCore));
        }
        let reason = doctor_failure(&output.stdout, &output.stderr);
        bail!("{distro}：{reason}");
    }
    let info: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(
        info["version"] == VERSION
            && info["bash"] == true
            && info["writable"] == true
            && info["wsl2"] == true,
        "{distro}：需要 WSL2、核心 {VERSION}、bash 和读写权限，实际 {info}"
    );
    Ok(info)
}

fn handshake(child: &mut Child) -> Result<(Channel, Channel)> {
    let mut key = [0; 32];
    for chunk in key.chunks_mut(16) {
        chunk.copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    }
    child
        .stdin
        .take()
        .context("缺少核心输入管道")?
        .write_all(&key)?;
    let mut output = child.stdout.take().context("缺少核心输出管道")?;
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut port = [0; 2];
        let _ = sender.send(
            output
                .read_exact(&mut port)
                .map(|_| u16::from_be_bytes(port)),
        );
    });
    let port = receiver
        .recv_timeout(HANDSHAKE)
        .context("启动 WSL 超时")??;
    let mut channel = dial(child, port, key)?;
    channel.send(&json!(["connect", VERSION]))?;
    let response = channel.read()?;
    ensure!(
        response[0] == "connected" && response[1] == VERSION,
        "WSL 连接失败：{response}"
    );
    let port = response[2]
        .as_u64()
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port != 0)
        .context("WSL 核心未提供控制通道，请更新到匹配版本")?;
    let mut control = dial(child, port, super::control_key(&key))?;
    control.send(&json!(["connect", VERSION]))?;
    ensure!(
        control.read()? == json!(["control_ready", VERSION]),
        "WSL 控制通道握手失败"
    );
    Ok((channel, control))
}

fn dial(child: &mut Child, port: u16, key: [u8; 32]) -> Result<Channel> {
    let start = std::time::Instant::now();
    let channel = loop {
        match TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_millis(500),
        ) {
            Ok(stream) => {
                let mut channel = Channel::new(stream, key)?;
                match channel.read() {
                    Ok(hello) => {
                        ensure!(hello == json!(["hello", VERSION]), "WSL 核心版本不一致");
                        break channel;
                    }
                    Err(error) if start.elapsed() >= HANDSHAKE || child.try_wait()?.is_some() => {
                        return Err(error).context("WSL 核心握手失败")
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
            Err(_) if start.elapsed() < HANDSHAKE => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => return Err(error).context("请检查 WSL localhost 转发"),
        }
    };
    Ok(channel)
}

pub fn connect(distro: &str) -> Result<Endpoint> {
    doctor(distro)?;
    let mut child = launch(distro, "serve")?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(if cfg!(test) {
            Stdio::inherit()
        } else {
            Stdio::null()
        })
        .spawn()?;
    let (channel, control) = match handshake(&mut child) {
        Ok(channel) => channel,
        Err(error) => {
            stop_launcher(child);
            return Err(error);
        }
    };
    Ok(Endpoint::Wsl(Remote {
        channel: Mutex::new(Some(channel)),
        control: Mutex::new(Some(control)),
        child: Mutex::new(Some(child)),
    }))
}

fn stop_launcher(mut child: Child) {
    // The Windows helper owns a kill-on-close job. Do not block recovery
    // indefinitely if the launcher cannot be reaped immediately.
    let _ = crate::workspace::terminate(&mut child);
    let started = std::time::Instant::now();
    while matches!(child.try_wait(), Ok(None)) && started.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl Remote {
    pub(super) fn close_launcher(&self) {
        let mut launcher = self.child.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(child) = launcher.take() {
            stop_launcher(child);
        }
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.channel = Mutex::new(None);
        self.control = Mutex::new(None);
        self.close_launcher();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doctor_reports_wsl_denial_even_when_only_stdout_contains_the_code() {
        let error = doctor_failure(b"Error code: Wsl/E_ACCESSDENIED\r\n", b"");
        assert!(error.contains("Wsl/E_ACCESSDENIED"));
        assert!(error.contains("低完整性"));
        assert!(doctor_failure(b"", b"git not found").contains("git not found"));
    }

    #[test]
    fn missing_core_requires_default_path_and_command_not_found() {
        let missing = b"/usr/bin/env: './.local/bin/vela-wsl': No such file or directory";
        assert!(missing_core(Some(127), missing, false));
        assert!(!missing_core(Some(126), missing, false));
        assert!(!missing_core(Some(127), missing, true));
        assert!(!missing_core(Some(127), b"Wsl/E_ACCESSDENIED", false));
    }

    #[test]
    #[ignore = "requires a WSL2 installation with isolated VELA_WSL_HOME"]
    fn live_wsl() -> Result<()> {
        env::var("VELA_WSL_HOME")?;
        let distro = env::var("VELA_WSL_DISTRO")?;
        let names = distributions()?;
        assert!(names.contains(&distro));
        assert!(names.iter().all(|name| !name.starts_with("docker-desktop")));
        let mut remote = connect(&distro)?;
        assert!(!remote.disconnected());
        let root = env::var("VELA_WSL_TEST_REPO")?;
        assert!(remote.register(Path::new("/mnt/c")).is_err());
        let repo = remote.register(Path::new(&root))?;
        remote.trust(&repo, &remote.preview(&repo)?.0)?;
        let engine = remote.add_engine(
            "WSL fixture",
            Path::new(&env::var("VELA_WSL_CORE")?),
            &["--acp-fixture".into()],
        )?;
        let probe = remote.probe_engine(&engine)?;
        ensure!(probe.status == "verified", "{}", probe.reason);
        let task = remote.create_with_engine(&repo, "跨环境任务", true, Some(&engine))?;
        assert!(remote
            .tasks()?
            .iter()
            .any(|entry| entry.id == task && entry.path.to_string_lossy().starts_with('/')));
        remote.prompt(&task, "写文件")?;
        let start = std::time::Instant::now();
        while !remote
            .events(&task, 0)?
            .iter()
            .any(|event| event.kind == "permission.request")
        {
            ensure!(start.elapsed() < HANDSHAKE, "等待审批超时");
            std::thread::sleep(Duration::from_millis(30));
        }
        remote.stop(&task)?;
        remote.archive(&task)?;
        assert!(!remote.tasks()?.iter().any(|entry| entry.id == task));
        if let Endpoint::Wsl(connection) = &mut remote {
            connection.close_launcher();
        }
        assert!(remote.revision().is_err());
        assert!(remote.disconnected());
        assert!(remote.tasks().is_err());
        let restored = connect(&distro)?;
        assert!(restored
            .repositories()?
            .iter()
            .any(|entry| entry.id == repo));
        assert!(restored
            .events(&task, 0)?
            .iter()
            .any(|event| event.kind == "permission.decision" && event.data["decision"] == "deny"));
        Ok(())
    }
}
