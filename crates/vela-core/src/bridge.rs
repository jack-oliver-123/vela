use crate::{
    workspace::CommitPreview, Core, Engine, Event, EvidenceEntry, IntegrationPreflight, McpServer,
    MemorySave, MemoryStatus, Repository, SkillInstallPreview, SkillPreview, SkillStatus, Task,
    VERSION,
};
use anyhow::{bail, ensure, Context, Result};
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

const LIMIT: usize = 32 * 1024 * 1024;
const HANDSHAKE: Duration = Duration::from_secs(8);

fn signature(key: &[u8], counter: u64, data: &[u8]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC key");
    mac.update(&counter.to_be_bytes());
    mac.update(data);
    mac
}

struct Channel {
    stream: TcpStream,
    key: [u8; 32],
    counter: u64,
}

impl Channel {
    fn new(stream: TcpStream, key: [u8; 32]) -> Result<Self> {
        ensure!(stream.peer_addr()?.ip().is_loopback(), "仅允许 loopback");
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(HANDSHAKE))?;
        stream.set_write_timeout(Some(HANDSHAKE))?;
        Ok(Self {
            stream,
            key,
            counter: 0,
        })
    }

    fn send(&mut self, value: &Value) -> Result<()> {
        let data = serde_json::to_vec(value)?;
        ensure!(data.len() <= LIMIT, "核心消息过大");
        let tag = signature(&self.key, self.counter, &data)
            .finalize()
            .into_bytes();
        self.stream.write_all(&(data.len() as u32).to_be_bytes())?;
        self.stream.write_all(&tag)?;
        self.stream.write_all(&data)?;
        self.counter += 1;
        Ok(())
    }

    fn read(&mut self) -> Result<Value> {
        let mut size = [0; 4];
        self.stream.read_exact(&mut size)?;
        let len = u32::from_be_bytes(size) as usize;
        ensure!(len <= LIMIT, "核心消息过大");
        let mut tag = [0; 32];
        self.stream.read_exact(&mut tag)?;
        let mut data = vec![0; len];
        self.stream.read_exact(&mut data)?;
        signature(&self.key, self.counter, &data)
            .verify_slice(&tag)
            .map_err(|_| anyhow::anyhow!("WSL 授权无效"))?;
        self.counter += 1;
        Ok(serde_json::from_slice(&data)?)
    }
}

pub enum Endpoint {
    Local(Arc<Core>),
    Wsl(Remote),
}

pub struct Remote {
    channel: Mutex<Option<Channel>>,
    #[cfg(windows)]
    child: std::process::Child,
}

impl Remote {
    fn call<T: serde::de::DeserializeOwned>(&self, method: &str, args: Value) -> Result<T> {
        let mut stored = self
            .channel
            .lock()
            .map_err(|_| anyhow::anyhow!("WSL 连接锁异常"))?;
        let mut channel = stored.take().context("WSL 已断开，请重新连接")?;
        channel.send(&json!([method, args]))?;
        let reply = channel.read().context("WSL 连接中断，操作结果未知")?;
        *stored = Some(channel);
        if let Some(error) = reply["error"].as_str() {
            bail!("{error}");
        }
        Ok(serde_json::from_value(reply["result"].clone())?)
    }
}

macro_rules! operations {
    ($($method:ident ($($arg:ident: $input:ty => $owned:ty $(; $convert:ident)?),*) -> $output:ty;)*) => {
        impl Endpoint {
            $(pub fn $method(&self, $($arg: $input),*) -> Result<$output> {
                match self {
                    Self::Local(core) => core.$method($($arg),*),
                    Self::Wsl(remote) => remote.call(stringify!($method), json!(($($arg,)*))),
                }
            })*
        }
        fn dispatch(core: &Arc<Core>, request: Value) -> Result<Value> {
            use std::borrow::Borrow;
            let (method, args): (String, Value) = serde_json::from_value(request)?;
            match method.as_str() {
                $(stringify!($method) => {
                    let ($($arg,)*): ($($owned,)*) = serde_json::from_value(args)?;
                    Ok(serde_json::to_value(core.$method($($arg $(.$convert())?),*)?)?)
                })*
                "revision" => Ok(json!(core.revision())),
                "templates" => Ok(json!(core.mcp_templates())),
                "verify" => {
                    let (task, tier): (String, String) = serde_json::from_value(args)?;
                    core.task(&task)?;
                    let worker = core.clone();
                    std::thread::spawn(move || {
                        if let Err(error) = crate::verify(worker.clone(), task.clone(), tier) {
                            if let Err(record) = worker.event(&task, "verify.error", json!({"reason":error.to_string()})) {
                                eprintln!("无法保存验收失败：{record}");
                            }
                        }
                    });
                    Ok(Value::Null)
                }
                _ => bail!("不支持的核心操作"),
            }
        }
    };
}

operations! {
    repositories() -> Vec<Repository>;
    tasks() -> Vec<Task>;
    engines() -> Vec<Engine>;
    mcp_servers() -> Vec<McpServer>;
    events(task: &str => String; borrow, cursor: i64 => i64) -> Vec<Event>;
    register(path: &Path => PathBuf; borrow) -> String;
    preview(repo: &str => String; borrow) -> (String, String);
    trust(repo: &str => String; borrow, hash: &str => String; borrow) -> ();
    create(repo: &str => String; borrow, title: &str => String; borrow, managed: bool => bool) -> String;
    create_with_engine(repo: &str => String; borrow, title: &str => String; borrow, managed: bool => bool, engine: Option<&str> => Option<String>; as_deref) -> String;
    local_branch_refs(repo: &str => String; borrow) -> Vec<String>;
    create_at_branch(repo: &str => String; borrow, title: &str => String; borrow, managed: bool => bool, engine: Option<&str> => Option<String>; as_deref, base_ref: &str => String; borrow) -> String;
    add_engine(name: &str => String; borrow, command: &Path => PathBuf; borrow, args: &[String] => Vec<String>; borrow) -> String;
    remove_engine(id: &str => String; borrow) -> ();
    probe_engine(id: &str => String; borrow) -> Engine;
    add_mcp_template(preset: &str => String; borrow) -> String;
    remove_mcp(id: &str => String; borrow) -> ();
    probe_mcp(id: &str => String; borrow) -> McpServer;
    policies() -> Vec<Value>;
    set_policy(pattern: &str => String; borrow, decision: &str => String; borrow, reason: &str => String; borrow) -> String;
    remove_policy(id: &str => String; borrow) -> ();
    prompt(task: &str => String; borrow, text: &str => String; borrow) -> ();
    prompt_from_mcp(task: &str => String; borrow, text: &str => String; borrow) -> crate::PromptDispatchResult;
    steer(task: &str => String; borrow, text: &str => String; borrow) -> ();
    queue(task: &str => String; borrow, text: &str => String; borrow) -> ();
    stop(task: &str => String; borrow) -> ();
    decide(request: &str => String; borrow, choice: &str => String; borrow) -> ();
    decide_builtin_chat(task: &str => String; borrow, turn: &str => String; borrow, request: &str => String; borrow, text: &str => String; borrow) -> ();
    diff(task: &str => String; borrow) -> String;
    preview_commit(task: &str => String; borrow) -> CommitPreview;
    commit(preview: &CommitPreview => CommitPreview; borrow, message: &str => String; borrow) -> String;
    checkpoint(task: &str => String; borrow, restore: bool => bool) -> String;
    sleep(task: &str => String; borrow) -> ();
    wake(task: &str => String; borrow) -> ();
    archive(task: &str => String; borrow) -> ();
    evidence(task: &str => String; borrow, run: &str => String; borrow, step: u64 => u64, name: &str => String; borrow) -> String;
    evidence_index(task: &str => String; borrow, run: &str => String; borrow, step: u64 => u64) -> Vec<EvidenceEntry>;
    repair(task: &str => String; borrow, run: &str => String; borrow) -> ();
    integration_preflight(task: &str => String; borrow) -> IntegrationPreflight;
    review_action(task: &str => String; borrow, action: &str => String; borrow) -> ();
    today() -> String;
    memory_enabled(task: &str => String; borrow) -> bool;
    set_memory(task: &str => String; borrow, enabled: bool => bool) -> ();
    memory_status(task: &str => String; borrow, project: bool => bool) -> MemoryStatus;
    memory(task: &str => String; borrow, project: bool => bool) -> String;
    save_memory(task: &str => String; borrow, project: bool => bool, expected: &str => String; borrow, content: &str => String; borrow) -> ();
    memory_candidate(task: &str => String; borrow, turn: &str => String; borrow) -> Option<String>;
    resolve_memory_candidate(task: &str => String; borrow, turn: &str => String; borrow, save: Option<MemorySave> => Option<MemorySave>) -> ();
    skills(task: Option<&str> => Option<String>; as_deref) -> Vec<SkillStatus>;
    preview_skill(name: &str => String; borrow) -> SkillPreview;
    set_skill_enabled(task: Option<&str> => Option<String>; as_deref, name: &str => String; borrow, enabled: Option<bool> => Option<bool>) -> ();
    trust_skill(task: &str => String; borrow, name: &str => String; borrow, digest: Option<&str> => Option<String>; as_deref) -> ();
    generate_skill() -> ();
    skill_feedback(task: &str => String; borrow, activation: i64 => i64, useful: bool => bool) -> ();
    preview_skill_install(task: &str => String; borrow, name: &str => String; borrow, target: &str => String; borrow) -> SkillInstallPreview;
    install_skill(task: &str => String; borrow, preview: SkillInstallPreview => SkillInstallPreview) -> String;
}

impl Endpoint {
    pub fn disconnected(&self) -> bool {
        match self {
            Self::Local(_) => false,
            Self::Wsl(remote) => match remote.channel.try_lock() {
                Ok(channel) => channel.is_none(),
                Err(std::sync::TryLockError::WouldBlock) => false,
                Err(std::sync::TryLockError::Poisoned(_)) => true,
            },
        }
    }

    pub fn revision(&self) -> Result<u64> {
        match self {
            Self::Local(core) => Ok(core.revision()),
            Self::Wsl(remote) => remote.call("revision", Value::Null),
        }
    }

    pub fn mcp_templates(&self) -> Result<Vec<crate::McpTemplate>> {
        match self {
            Self::Local(core) => Ok(core.mcp_templates()),
            Self::Wsl(remote) => remote.call("templates", Value::Null),
        }
    }

    pub fn verify(&self, task: String, tier: String) -> Result<()> {
        match self {
            Self::Local(core) => crate::verify(core.clone(), task, tier),
            Self::Wsl(remote) => remote.call("verify", json!([task, tier])),
        }
    }

    #[cfg(windows)]
    pub fn windows(&self) -> Result<&Arc<Core>> {
        match self {
            Self::Local(core) => Ok(core),
            Self::Wsl(_) => bail!("WSL 不支持 Windows ConPTY"),
        }
    }
}

fn accept_client(listener: TcpListener, key: [u8; 32]) -> Result<Channel> {
    let start = std::time::Instant::now();
    loop {
        ensure!(start.elapsed() < HANDSHAKE, "WSL 连接超时");
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        // Winsock inherits the listener's nonblocking mode. Framed reads
        // must wait for the peer, subject to the handshake timeout.
        stream.set_nonblocking(false)?;
        let mut channel = Channel::new(stream, key)?;
        let remaining = HANDSHAKE.saturating_sub(start.elapsed());
        ensure!(!remaining.is_zero(), "WSL 连接超时");
        channel.stream.set_read_timeout(Some(remaining))?;
        // A localhost forwarder can open and drop the first connection.
        // Only retry a transport disconnect, never an authentication failure.
        let reply = channel
            .send(&json!(["hello", VERSION]))
            .and_then(|_| channel.read());
        match reply {
            Err(error)
                if error.downcast_ref::<std::io::Error>().is_some_and(|e| {
                    matches!(
                        e.kind(),
                        std::io::ErrorKind::UnexpectedEof
                            | std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::BrokenPipe
                            | std::io::ErrorKind::ConnectionAborted
                    )
                }) =>
            {
                continue
            }
            result => ensure!(result? == json!(["connect", VERSION]), "核心版本不一致"),
        }
        return Ok(channel);
    }
}

pub fn serve() -> Result<()> {
    let mut key = [0; 32];
    std::io::stdin().read_exact(&mut key)?;
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    std::io::stdout().write_all(&listener.local_addr()?.port().to_be_bytes())?;
    std::io::stdout().flush()?;
    let mut channel = accept_client(listener, key)?;
    let core = match Core::open(crate::home()?) {
        Ok(core) => core,
        Err(error) => {
            channel.send(&json!({"error":error.to_string()}))?;
            return Err(error);
        }
    };
    channel.send(&json!(["connected", VERSION]))?;
    channel.stream.set_read_timeout(None)?;
    loop {
        let request = channel.read()?;
        let response = match dispatch(&core, request) {
            Ok(result) => json!({"result":result}),
            Err(error) => json!({"error":format!("{error:#}")}),
        };
        channel.send(&response)?;
    }
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{connect, distributions, doctor, install_core, MissingCore};

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn mcp_bridge_dispatch_round_trips_the_prompt_result() -> Result<()> {
        let home = tempfile::tempdir()?;
        let repo = crate::tests::repo();
        let core = Core::open(home.path().into())?;
        let task = core.create(&core.register(repo.path())?, "桥接", false)?;
        let response = dispatch(&core, json!(["prompt_from_mcp", [task, "首轮"]]))?;
        assert_eq!(response["status"], "pending_approval");
        let result: crate::PromptDispatchResult = serde_json::from_value(response)?;
        let crate::PromptDispatchResult::PendingApproval { req_id, .. } = result else {
            bail!("应返回待审")
        };
        dispatch(&core, json!(["decide", [req_id, "deny"]]))?;
        assert_eq!(core.task(&task)?.state, "READY_FOR_REVIEW");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn builtin_chat_approval_round_trips_local_and_remote_arguments() -> Result<()> {
        let home = tempfile::tempdir()?;
        let repo = crate::tests::repo();
        let core = Core::open(home.path().into())?;
        let task = core.create_with_engine(
            &core.register(repo.path())?,
            "桥接",
            false,
            Some(crate::kernel::ENGINE_ID),
        )?;
        let turn = crate::id();
        core.active()?.insert(
            task.clone(),
            crate::Active {
                turn: turn.clone(),
                ..Default::default()
            },
        );
        let local = Endpoint::Local(core.clone());
        for (call, text, expected) in [
            ("local", "允许这一次", "allow_once"),
            ("remote", "拒绝", "deny"),
        ] {
            let request = format!("kernel-{call}");
            let answer = core.request_approval_inner(
                &task,
                Some(&turn),
                &request,
                "kernel:write_file:test",
                Some(call),
            )?;
            if call == "local" {
                local.decide_builtin_chat(&task, &turn, &request, text)?;
            } else {
                assert!(dispatch(
                    &core,
                    json!(["decide_builtin_chat", [task, turn, request, text, "user"]])
                )
                .is_err());
                dispatch(
                    &core,
                    json!(["decide_builtin_chat", [task, turn, request, text]]),
                )?;
            }
            assert_eq!(answer.blocking_recv()?, expected);
        }
        Ok(())
    }

    #[test]
    fn disconnected_probe_does_not_consume_the_bridge_listener() -> Result<()> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let worker = std::thread::spawn(move || accept_client(listener, [7; 32]));
        let mut probe = Channel::new(TcpStream::connect(address)?, [7; 32])?;
        assert_eq!(probe.read()?, json!(["hello", VERSION]));
        drop(probe);
        let mut client = Channel::new(TcpStream::connect(address)?, [7; 32])?;
        assert_eq!(client.read()?, json!(["hello", VERSION]));
        client.send(&json!(["connect", VERSION]))?;
        let mut server = worker.join().unwrap()?;
        server.send(&json!("connected"))?;
        assert_eq!(client.read()?, "connected");
        Ok(())
    }

    #[test]
    fn wrong_key_and_replay_are_rejected() -> Result<()> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let mut sender = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let mut receiver = Channel::new(listener.accept()?.0, [8; 32])?;
        sender.send(&json!("hello"))?;
        assert!(receiver.read().is_err());
        receiver.key = sender.key;
        sender.counter = 0;
        sender.send(&json!("hello"))?;
        assert_eq!(receiver.read()?, "hello");
        sender.counter = 0;
        sender.send(&json!("hello"))?;
        assert!(receiver.read().is_err());
        Ok(())
    }
}
