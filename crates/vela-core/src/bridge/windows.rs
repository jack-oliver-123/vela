use super::*;
use std::{
    env,
    net::Ipv4Addr,
    process::{Child, Command, Stdio},
    sync::mpsc,
};

fn wsl() -> Result<Command> {
    let mut command = crate::workspace::job(&env::current_dir()?, "run")?;
    command.arg(
        PathBuf::from(env::var_os("SystemRoot").context("缺少 SystemRoot")?)
            .join("System32/wsl.exe"),
    );
    Ok(command)
}

pub fn distributions() -> Result<Vec<String>> {
    let output = wsl()?.args(["--list", "--quiet"]).output()?;
    ensure!(output.status.success(), "WSL 未安装或无法枚举发行版");
    let names = if output.stdout.contains(&0) {
        let wide = output
            .stdout
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect::<Vec<_>>();
        String::from_utf16(&wide)?
    } else {
        String::from_utf8(output.stdout)?
    };
    Ok(names
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty() && !name.starts_with("docker-desktop"))
        .map(String::from)
        .collect())
}

fn launch(distro: &str, action: &str) -> Result<Command> {
    ensure!(
        !distro.is_empty() && !distro.starts_with('-'),
        "无效 WSL 发行版"
    );
    let mut command = wsl()?;
    command.args([
        "--distribution",
        distro,
        "--cd",
        "~",
        "--exec",
        "/usr/bin/env",
    ]);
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

pub fn doctor(distro: &str) -> Result<Value> {
    let output = launch(distro, "doctor")?.output()?;
    ensure!(
        output.status.success(),
        "{distro}：无法运行核心，请检查 ~/.local/bin/vela-wsl、Git 和目录权限：{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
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
    channel.send(&json!(["connect", VERSION]))?;
    let response = channel.read()?;
    ensure!(
        response == json!(["connected", VERSION]),
        "WSL 连接失败：{response}"
    );
    channel
        .stream
        .set_read_timeout(Some(Duration::from_secs(65)))?;
    Ok(channel)
}

pub fn connect(distro: &str) -> Result<Endpoint> {
    doctor(distro)?;
    let child = launch(distro, "serve")?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut remote = Remote {
        channel: Mutex::new(None),
        child,
    };
    let channel = handshake(&mut remote.child)?;
    remote.channel = Mutex::new(Some(channel));
    Ok(Endpoint::Wsl(remote))
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.channel = Mutex::new(None);
        let _ = crate::workspace::terminate(&mut self.child);
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a WSL2 installation with isolated VELA_WSL_HOME"]
    fn live_wsl() -> Result<()> {
        env::var("VELA_WSL_HOME")?;
        let distro = env::var("VELA_WSL_DISTRO")?;
        assert!(distributions()?.contains(&distro));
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
            .events(&task, 0)?
            .iter()
            .any(|event| event.kind == "permission.decision" && event.data["decision"] == "deny"));
        Ok(())
    }
}
