use super::*;
use std::{
    env,
    net::Ipv4Addr,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::Instant,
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
    let default_binary = default_wsl_binary();
    let binary = env::var("VELA_WSL_CORE").unwrap_or_else(|_| default_binary.into());
    ensure!(
        binary.starts_with('/') || binary == default_binary,
        "需要 WSL 核心绝对路径"
    );
    command.args([&binary, action]);
    Ok(command)
}

fn default_wsl_binary() -> &'static str {
    if crate::IS_PREVIEW {
        "./.local/bin/vela-wsl-preview"
    } else {
        "./.local/bin/vela-wsl"
    }
}

fn doctor_failure(stdout: &[u8], stderr: &[u8]) -> String {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    if stdout.contains("Wsl/E_ACCESSDENIED") || stderr.contains("Wsl/E_ACCESSDENIED") {
        return "Windows 拒绝启动 WSL（Wsl/E_ACCESSDENIED），请检查 Vela 和 vela-native.exe 是否以低完整性级别运行".into();
    }
    let detail = format!("{stderr}\n{stdout}");
    format!(
        "无法运行核心，请检查 {}、Git 和目录权限。{}",
        default_wsl_binary(),
        detail.trim()
    )
}

#[derive(Debug)]
pub struct MissingCore;

impl std::fmt::Display for MissingCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "未找到 {}，可从当前安装包安装", default_wsl_binary())
    }
}

fn missing_core(code: Option<i32>, stderr: &[u8], custom: bool) -> bool {
    !custom && code == Some(127) && String::from_utf8_lossy(stderr).contains(default_wsl_binary())
}

const INSTALL: &str = include_str!("install-wsl-core.sh");

/// doctor/install 是连接 WSL 的前置步骤，握手的 8 秒预算在它们之后，
/// 保护不到这里：之前用 `Command::output` 裸等，发行版卡住（首次冷
/// 启动、更新后首启、VM 无响应）会让 spawn_blocking 线程与设置页 busy
/// 永久挂死（issue #144）。两者都必须有界，超时终止子进程并报错，
/// 前端 finally 才能恢复 busy。
/// doctor 只跑一次核心自检，60 秒足够容忍 WSL 冷启动（VM 拉起 +
/// 发行版启动在慢盘上可达数十秒），又不至于让用户对着禁用按钮干等。
const DOCTOR_TIMEOUT: Duration = Duration::from_secs(60);
/// install 在冷启动之外还要经 drvfs 把核心二进制拷进发行版，
/// 给 doctor 的两倍。
const INSTALL_TIMEOUT: Duration = Duration::from_secs(120);
/// doctor 输出是一行 JSON、install 只回错误信息，1 MiB 绰绰有余；
/// 超限由 run_bounded 终止并报错，stderr 截断排空不阻塞。
const WSL_OUTPUT_CAP: usize = 1024 * 1024;

/// 有界运行一条 WSL 前置命令：超时 kill 直接子进程（命令经 job
/// helper 启动，helper 在 KILL_ON_JOB_CLOSE 的 Job Object 内，
/// wsl.exe 随 job 关闭被一并回收），并把超时翻译成可行动的错误。
fn run_wsl(
    command: &mut Command,
    distro: &str,
    action: &str,
    timeout: Duration,
) -> Result<crate::workspace::BoundedOutput> {
    let started = Instant::now();
    crate::workspace::run_bounded(command, timeout, WSL_OUTPUT_CAP, WSL_OUTPUT_CAP).map_err(
        |error| {
            if started.elapsed() >= timeout {
                // Keep the original error: it carries terminate/kill
                // failures, unreaped state and the stderr tail, which
                // must not be swallowed by the friendlier wording
                // (issue #434). The outer wording must not claim the
                // child was terminated either; only the original error
                // states how termination actually went.
                anyhow::anyhow!(
                    "{distro}：{action}超过 {} 秒未完成；请确认该 WSL 发行版能正常启动后重试（{error:#}）",
                    timeout.as_secs()
                )
            } else {
                error.context(format!("{distro}：{action}失败"))
            }
        },
    )
}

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
    let mut command = wsl(distro)?;
    let install_name = default_wsl_binary()
        .rsplit('/')
        .next()
        .unwrap_or("vela-wsl");
    command
        .arg("--cd")
        .arg(source.parent().context("找不到安装目录")?)
        .args(["--exec", "/bin/sh", "-c", INSTALL, "sh", install_name]);
    let output = run_wsl(&mut command, distro, "安装 WSL 核心", INSTALL_TIMEOUT)?;
    ensure!(
        output.status.success(),
        "安装失败，未覆盖已有核心：{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

pub fn doctor(distro: &str) -> Result<Value> {
    let mut command = launch(distro, "doctor")?;
    let output = run_wsl(&mut command, distro, "WSL 核心检查", DOCTOR_TIMEOUT)?;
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

fn handshake(child: &mut Child) -> Result<Channel> {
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
    let start = std::time::Instant::now();
    let mut channel = loop {
        match TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_millis(500),
        ) {
            Ok(stream) => {
                let mut channel = Channel::new(stream, key)?;
                match channel.read() {
                    Ok(hello) => {
                        ensure!(
                            hello == json!(["hello", VERSION, PROTOCOL]),
                            "WSL 核心版本不一致"
                        );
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
    channel.send(&json!(["connect", VERSION, PROTOCOL]))?;
    let response = channel.read()?;
    ensure!(
        response == json!(["connected", VERSION, PROTOCOL]),
        "WSL 连接失败：{response}"
    );
    // Per-call deadlines in Remote cover queueing, sending and waiting
    // for the reply matched by request id; the socket itself stays open
    // for other calls. Replace the handshake write timeout with the
    // session write stall bound too, not just the read side (#182/#394).
    enter_session(&channel.stream)?;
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
    // A failed handshake must not leak the serve child: Remote's Drop
    // only reaps it once construction succeeds.
    let channel = match handshake(&mut child) {
        Ok(channel) => channel,
        Err(error) => {
            let _ = crate::workspace::terminate(&mut child);
            let _ = child.wait();
            return Err(error);
        }
    };
    Ok(Endpoint::Wsl(Remote::new(channel, child)?))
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
    fn run_wsl_kills_a_hung_child_at_the_deadline() {
        // issue #144：doctor/install 卡住必须在期限内终止并报错，
        // 不能让 spawn_blocking 线程与设置页 busy 永久挂死。
        let mut command = Command::new("cmd.exe");
        command.args(["/C", "ping -n 30 127.0.0.1 >NUL"]);
        let started = Instant::now();
        let error = run_wsl(
            &mut command,
            "Ubuntu",
            "WSL 核心检查",
            Duration::from_millis(300),
        )
        .err()
        .expect("hung child must time out");
        assert!(error.to_string().contains("未完成"), "{error}");
        assert!(error.to_string().contains("Ubuntu"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn run_wsl_returns_output_of_a_fast_child() {
        let mut command = Command::new("cmd.exe");
        command.args(["/C", "echo vela"]);
        let output = run_wsl(
            &mut command,
            "Ubuntu",
            "WSL 核心检查",
            Duration::from_secs(30),
        )
        .unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("vela"));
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
            .events_page(&task, 0, 5_000)?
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
            crate::workspace::terminate(&mut connection.child)?;
            connection.child.wait()?;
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
            .events_page(&task, 0, 5_000)?
            .iter()
            .any(|event| event.kind == "permission.decision" && event.data["decision"] == "deny"));
        Ok(())
    }
}
