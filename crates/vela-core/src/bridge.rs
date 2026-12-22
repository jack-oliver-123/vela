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
/// Read budget for ordinary bridge calls.
const CALL_TIMEOUT: Duration = Duration::from_secs(65);

/// Per-operation read budget for a bridge call. The budget must cover the
/// operation's own internal deadlines, otherwise a legitimate slow call is
/// judged dead by the bridge first and the channel is lost with it:
/// - `probe_engine`: ACP initialize/auth/session-new allow 10s each and the
///   write probe another 90s (120s sequential worst case).
/// - `probe_mcp`: MCP initialize allows 120s and tools/list another 30s
///   (150s sequential worst case).
///
/// Both get a margin for process spawn and profile digest checks around the
/// probe itself.
fn call_timeout(method: &str) -> Duration {
    match method {
        "probe_engine" => Duration::from_secs(120 + 60),
        "probe_mcp" => Duration::from_secs(150 + 60),
        _ => CALL_TIMEOUT,
    }
}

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
        self.call_with_timeout(method, args, call_timeout(method))
    }

    fn call_with_timeout<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        args: Value,
        timeout: Duration,
    ) -> Result<T> {
        let mut stored = self
            .channel
            .lock()
            .map_err(|_| anyhow::anyhow!("WSL 连接锁异常"))?;
        let mut channel = stored.take().context("WSL 已断开，请重新连接")?;
        // On any failure below the channel is dropped instead of restored:
        // framing and the HMAC counter may no longer line up with a late
        // reply, so the endpoint stays explicitly disconnected until the
        // user reconnects, and the interrupted operation is not resent.
        channel
            .stream
            .set_read_timeout(Some(timeout))
            .context("WSL 连接中断，操作结果未知，请重新连接")?;
        channel
            .send(&json!([method, args]))
            .context("WSL 连接中断，操作结果未知，请重新连接")?;
        let reply = channel.read().map_err(|error| {
            let timed_out = error.downcast_ref::<std::io::Error>().is_some_and(|e| {
                matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                )
            });
            if timed_out {
                anyhow::anyhow!(
                    "WSL 操作 {method} 超过 {} 秒未返回，连接已断开、操作结果未知，请重新连接后确认状态，不要直接重发",
                    timeout.as_secs()
                )
            } else {
                error.context("WSL 连接中断，操作结果未知，请重新连接")
            }
        })?;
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
    pending_approval(task: &str => String; borrow) -> Option<crate::Approval>;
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
                None,
                true,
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
    fn probe_budgets_cover_their_internal_deadlines() {
        // ACP probe: 10s initialize + 10s auth + 10s session/new + 90s write
        // probe. MCP probe: 120s initialize + 30s tools/list. The bridge
        // budget must exceed both, or a legitimate slow probe is judged
        // dead by the bridge and takes the channel down with it.
        assert!(call_timeout("probe_engine") > Duration::from_secs(120));
        assert!(call_timeout("probe_mcp") > Duration::from_secs(150));
        assert_eq!(call_timeout("revision"), CALL_TIMEOUT);
        assert_eq!(call_timeout("tasks"), CALL_TIMEOUT);
    }

    #[cfg(not(windows))]
    fn remote_with_delayed_reply(delay: Duration) -> Result<Remote> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                if let Ok(mut server) = Channel::new(stream, [7; 32]) {
                    let _ = server.read();
                    std::thread::sleep(delay);
                    let _ = server.send(&json!({"result": "ok"}));
                }
            }
        });
        Ok(Remote {
            channel: Mutex::new(Some(client)),
        })
    }

    #[cfg(not(windows))]
    #[test]
    fn slow_reply_within_budget_succeeds_and_keeps_the_channel() -> Result<()> {
        let remote = remote_with_delayed_reply(Duration::from_millis(150))?;
        let reply: String =
            remote.call_with_timeout("probe_mcp", Value::Null, Duration::from_secs(5))?;
        assert_eq!(reply, "ok");
        assert!(!Endpoint::Wsl(remote).disconnected());
        Ok(())
    }

    #[cfg(not(windows))]
    #[test]
    fn read_timeout_disconnects_explicitly_without_resending() -> Result<()> {
        let remote = remote_with_delayed_reply(Duration::from_millis(500))?;
        let error = remote
            .call_with_timeout::<String>("probe_engine", Value::Null, Duration::from_millis(50))
            .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("连接已断开"), "{message}");
        assert!(message.contains("不要直接重发"), "{message}");
        let endpoint = Endpoint::Wsl(remote);
        assert!(endpoint.disconnected());
        // The channel is not silently restored: the next call reports the
        // disconnected state instead of resending on a desynced stream.
        let Endpoint::Wsl(remote) = &endpoint else {
            bail!("应为 WSL endpoint")
        };
        let error = remote
            .call_with_timeout::<String>("revision", Value::Null, Duration::from_secs(5))
            .unwrap_err();
        assert!(format!("{error:#}").contains("已断开"), "{error:#}");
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
