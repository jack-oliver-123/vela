use crate::{
    workspace::CommitPreview, Core, Engine, Event, EvidenceEntry, IntegrationPreflight, McpServer,
    Repository, Task, VERSION,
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
    time::{Duration, Instant},
};

const LIMIT: usize = 32 * 1024 * 1024;
const CONTROL_LIMIT: usize = 16 * 1024;
const HANDSHAKE: Duration = Duration::from_secs(8);
const HANDSHAKE_FRAME_LIMIT: usize = 1024;
const HANDSHAKE_PEER_TIMEOUT: Duration = Duration::from_millis(750);
const HANDSHAKE_ATTEMPTS: usize = 16;

fn signature(key: &[u8], counter: u64, data: &[u8]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC key");
    mac.update(&counter.to_be_bytes());
    mac.update(data);
    mac
}

// A control lane belongs to this launcher session, and its signed frames
// cannot be mistaken for the normal lane's frames.
fn control_key(key: &[u8; 32]) -> [u8; 32] {
    signature(key, 0, b"vela-wsl-control-v1")
        .finalize()
        .into_bytes()
        .into()
}

fn is_control_method(method: &str) -> bool {
    matches!(method, "stop" | "decide")
}

struct CappedFrame {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for CappedFrame {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(std::io::Error::other("bridge frame limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn encode_frame(value: &Value, limit: usize) -> Result<Vec<u8>> {
    let mut frame = CappedFrame {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut frame, value).context("核心消息过大，请缩小请求范围")?;
    Ok(frame.bytes)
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
        self.send_frame(&encode_frame(value, LIMIT)?)
    }

    fn send_response(&mut self, value: &Value, limit: usize) -> Result<()> {
        let data = encode_frame(value, limit).or_else(|_| {
            encode_frame(
                &json!({"error":"核心响应过大，请缩小事件或差异查询范围"}),
                limit,
            )
        })?;
        self.send_frame(&data)
    }

    fn send_frame(&mut self, data: &[u8]) -> Result<()> {
        let tag = signature(&self.key, self.counter, data)
            .finalize()
            .into_bytes();
        self.stream.write_all(&(data.len() as u32).to_be_bytes())?;
        self.stream.write_all(&tag)?;
        self.stream.write_all(data)?;
        self.counter += 1;
        Ok(())
    }

    fn read(&mut self) -> Result<Value> {
        self.read_frame(LIMIT, None)
    }

    fn read_exact(&mut self, buffer: &mut [u8], until: Option<Instant>) -> Result<()> {
        let Some(until) = until else {
            return Ok(self.stream.read_exact(buffer)?);
        };
        let mut remaining = buffer;
        while !remaining.is_empty() {
            let duration = until.saturating_duration_since(Instant::now());
            ensure!(!duration.is_zero(), "WSL 响应读取超时");
            self.stream.set_read_timeout(Some(duration))?;
            match self.stream.read(remaining) {
                Ok(0) => bail!("WSL 读取已断开"),
                Ok(count) => remaining = &mut remaining[count..],
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    fn read_frame(&mut self, limit: usize, until: Option<Instant>) -> Result<Value> {
        let mut size = [0; 4];
        self.read_exact(&mut size, until)?;
        let len = u32::from_be_bytes(size) as usize;
        ensure!(len <= limit, "核心消息过大");
        let mut tag = [0; 32];
        self.read_exact(&mut tag, until)?;
        let mut data = vec![0; len];
        self.read_exact(&mut data, until)?;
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
    control: Mutex<Option<Channel>>,
    #[cfg(windows)]
    child: Mutex<Option<std::process::Child>>,
}

fn response_timeout(method: &str) -> Duration {
    // ACP probe can wait for initialization, auth, and a 90s prompt;
    // MCP can wait 120s for initialize plus 30s for tools/list.
    Duration::from_secs(match method {
        "probe_engine" | "probe_mcp" => 180,
        _ => 65,
    })
}

impl Remote {
    fn call<T: serde::de::DeserializeOwned>(&self, method: &str, args: Value) -> Result<T> {
        let control = is_control_method(method);
        let limit = if control { CONTROL_LIMIT } else { LIMIT };
        // Local encoding failure writes no bytes and must not drop a healthy connection.
        let request = encode_frame(&json!([method, args]), limit)?;
        let mut stored = if control {
            // There is at most one control call in flight, and no waiting queue
            // can grow behind it. An explicit busy result has not been sent.
            self.control
                .try_lock()
                .map_err(|_| anyhow::anyhow!("WSL 控制通道忙，操作未发送"))?
        } else {
            self.channel
                .lock()
                .map_err(|_| anyhow::anyhow!("WSL 连接锁异常"))?
        };
        let mut channel = stored.take().with_context(|| {
            if control {
                "WSL 控制通道已断开，请重新连接"
            } else {
                "WSL 已断开，请重新连接"
            }
        })?;
        let reply = channel.send_frame(&request).and_then(|()| {
            channel.read_frame(limit, Some(Instant::now() + response_timeout(method)))
        });
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => {
                // Neither a partial write nor a lost response proves the operation was not run.
                // Close the old transport and launcher so an explicit reconnect can start fresh.
                drop(channel);
                if control {
                    return Err(error).context(
                        "WSL 控制通道中断，操作结果未知。请检查状态后再重新连接；不会自动重试",
                    );
                }
                #[cfg(windows)]
                self.close_launcher();
                return Err(error)
                    .context("WSL 已断开，操作结果未知。请在设置中重新连接；不会自动重试");
            }
        };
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
    memory(task: &str => String; borrow, project: bool => bool) -> String;
    save_memory(task: &str => String; borrow, project: bool => bool, expected: &str => String; borrow, content: &str => String; borrow) -> ();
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
    let deadline = Instant::now() + HANDSHAKE;
    let mut attempts = 0;
    loop {
        ensure!(Instant::now() < deadline, "WSL 连接超时");
        ensure!(attempts < HANDSHAKE_ATTEMPTS, "WSL 握手重试次数已用尽");
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        attempts += 1;
        // Winsock inherits the listener's nonblocking mode.
        stream.set_nonblocking(false)?;
        let mut channel = Channel::new(stream, key)?;
        let until = deadline.min(Instant::now() + HANDSHAKE_PEER_TIMEOUT);
        let write_budget = until.saturating_duration_since(Instant::now());
        ensure!(!write_budget.is_zero(), "WSL 连接超时");
        channel.stream.set_write_timeout(Some(write_budget))?;
        let reply = channel
            .send(&json!(["hello", VERSION]))
            .and_then(|_| channel.read_frame(HANDSHAKE_FRAME_LIMIT, Some(until)));
        match reply {
            Ok(value) => ensure!(value == json!(["connect", VERSION]), "核心版本不一致"),
            // Nothing unauthenticated can become a connected client. Reject
            // this one and let a healthy peer finish within the shared budget.
            Err(_) => {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
        }
        channel.stream.set_write_timeout(Some(HANDSHAKE))?;
        return Ok(channel);
    }
}

fn serve_lane(
    mut channel: Channel,
    control: bool,
    mut execute: impl FnMut(Value) -> Result<Value>,
) -> Result<()> {
    let limit = if control { CONTROL_LIMIT } else { LIMIT };
    channel.stream.set_read_timeout(None)?;
    loop {
        let request = channel.read_frame(limit, None)?;
        let method = request.get(0).and_then(Value::as_str);
        let result = match method {
            Some(method) if is_control_method(method) == control => execute(request),
            _ => Err(anyhow::anyhow!("WSL 请求使用了错误的通道")),
        };
        let response = match result {
            Ok(result) => json!({"result":result}),
            Err(error) => json!({"error":format!("{error:#}")}),
        };
        channel.send_response(&response, limit)?;
    }
}

pub fn serve() -> Result<()> {
    let mut key = [0; 32];
    std::io::stdin().read_exact(&mut key)?;
    let bind = || -> Result<TcpListener> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        Ok(listener)
    };
    let listener = bind()?;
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
    let control_listener = bind()?;
    // The port is announced inside the signed primary session.
    channel.send(&json!([
        "connected",
        VERSION,
        control_listener.local_addr()?.port()
    ]))?;
    let mut control = accept_client(control_listener, control_key(&key))?;
    control.send(&json!(["control_ready", VERSION]))?;
    let close_control = control.stream.try_clone()?;
    let control_core = Arc::clone(&core);
    std::thread::spawn(move || {
        let _ = serve_lane(control, true, |request| dispatch(&control_core, request));
    });
    let result = serve_lane(channel, false, |request| dispatch(&core, request));
    let _ = close_control.shutdown(std::net::Shutdown::Both);
    result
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

#[cfg(test)]
mod frame_responses {
    use super::*;

    #[test]
    fn oversized_reply_is_a_bounded_error_and_next_frame_stays_authenticated() -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let stream = TcpStream::connect(listener.local_addr()?)?;
        let (peer, _) = listener.accept()?;
        let mut sender = Channel::new(stream, [7; 32])?;
        let mut receiver = Channel::new(peer, [7; 32])?;
        let limit = 128;
        let big = json!({"result":"字".repeat(100)});
        assert!(encode_frame(&big, limit).is_err());
        sender.send_response(&big, limit)?;
        assert!(receiver.read()?["error"].as_str().unwrap().contains("过大"));
        sender.send_response(&json!({"result":true}), limit)?;
        assert_eq!(receiver.read()?, json!({"result":true}));
        Ok(())
    }
}

#[cfg(test)]
mod operation_timeouts {
    use super::*;

    #[test]
    fn slow_probe_budgets_do_not_extend_other_calls() {
        assert!(response_timeout("probe_engine") > Duration::from_secs(145));
        assert!(response_timeout("probe_mcp") > Duration::from_secs(150));
        assert_eq!(response_timeout("revision"), Duration::from_secs(65));
        assert_eq!(HANDSHAKE, Duration::from_secs(8));
    }
}

#[cfg(test)]
mod explicit_reconnect_tests {
    use super::*;

    #[test]
    fn lost_reply_invalidates_channel_until_explicit_replacement() -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let stream = TcpStream::connect(listener.local_addr()?)?;
        let (peer, _) = listener.accept()?;
        let first = Remote {
            control: Mutex::new(None),
            channel: Mutex::new(Some(Channel::new(stream, [1; 32])?)),
            #[cfg(windows)]
            child: Mutex::new(None),
        };
        let worker =
            std::thread::spawn(move || -> Result<Value> { Channel::new(peer, [1; 32])?.read() });
        let error = first.call::<u64>("revision", json!([])).unwrap_err();
        assert!(error.to_string().contains("操作结果未知"));
        assert_eq!(worker.join().unwrap()?, json!(["revision", []]));
        assert!(first
            .call::<u64>("revision", json!([]))
            .unwrap_err()
            .to_string()
            .contains("请重新连接"));

        let stream = TcpStream::connect(listener.local_addr()?)?;
        let (peer, _) = listener.accept()?;
        let replacement = Remote {
            control: Mutex::new(None),
            channel: Mutex::new(Some(Channel::new(stream, [2; 32])?)),
            #[cfg(windows)]
            child: Mutex::new(None),
        };
        let worker = std::thread::spawn(move || -> Result<()> {
            let mut server = Channel::new(peer, [2; 32])?;
            assert_eq!(server.read()?, json!(["revision", []]));
            server.send(&json!({"result":1}))
        });
        assert_eq!(replacement.call::<u64>("revision", json!([]))?, 1);
        worker.join().unwrap()?;
        Ok(())
    }
}

#[cfg(all(test, not(windows)))]
mod control_lane_tests {
    use super::*;

    fn pair(key: [u8; 32]) -> Result<(Channel, Channel)> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let client = TcpStream::connect(listener.local_addr()?)?;
        let (server, _) = listener.accept()?;
        Ok((Channel::new(client, key)?, Channel::new(server, key)?))
    }

    #[test]
    fn waiting_normal_request_does_not_block_control_responses() -> Result<()> {
        use std::sync::mpsc;
        let key = [7; 32];
        let (client, server) = pair(key)?;
        let (control_client, control_server) = pair(control_key(&key))?;
        let remote = Arc::new(Remote {
            channel: Mutex::new(Some(client)),
            control: Mutex::new(Some(control_client)),
        });
        let (started, waiting) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let normal_worker = std::thread::spawn(move || {
            serve_lane(server, false, |_| {
                started.send(())?;
                gate.recv_timeout(Duration::from_secs(3))?;
                Ok(json!("finished after control"))
            })
        });
        let control_worker = std::thread::spawn(move || {
            serve_lane(control_server, true, |request| Ok(request[0].clone()))
        });
        let read_client = Arc::clone(&remote);
        let slow = std::thread::spawn(move || read_client.call::<String>("revision", json!([])));
        waiting.recv_timeout(Duration::from_secs(3))?;
        assert_eq!(remote.call::<String>("stop", json!(["fixture"]))?, "stop");
        assert_eq!(
            remote.call::<String>("decide", json!(["approval", "deny"]))?,
            "decide"
        );
        assert!(!slow.is_finished());
        release.send(())?;
        assert_eq!(slow.join().unwrap()?, "finished after control");
        drop(remote);
        assert!(normal_worker.join().unwrap().is_err());
        assert!(control_worker.join().unwrap().is_err());
        Ok(())
    }

    #[test]
    fn control_lane_cannot_dispatch_normal_methods() -> Result<()> {
        let (mut client, server) = pair(control_key(&[8; 32]))?;
        let worker = std::thread::spawn(move || {
            serve_lane(server, true, |_| {
                panic!("a normal method reached control dispatch")
            })
        });
        client.send(&json!(["revision", []]))?;
        assert!(client.read()?["error"].as_str().unwrap().contains("通道"));
        drop(client);
        assert!(worker.join().unwrap().is_err());
        Ok(())
    }
    #[test]
    fn busy_or_disconnected_control_does_not_use_normal_lane() -> Result<()> {
        let key = [9; 32];
        let (client, server) = pair(key)?;
        let (control_client, control_server) = pair(control_key(&key))?;
        let remote = Remote {
            channel: Mutex::new(Some(client)),
            control: Mutex::new(Some(control_client)),
        };
        let held = remote.control.lock().unwrap();
        assert!(remote
            .call::<Value>("stop", json!(["fixture"]))
            .unwrap_err()
            .to_string()
            .contains("未发送"));
        drop(held);
        drop(control_server);
        assert!(remote
            .call::<Value>("stop", json!(["fixture"]))
            .unwrap_err()
            .to_string()
            .contains("结果未知"));
        let normal =
            std::thread::spawn(move || serve_lane(server, false, |request| Ok(request[0].clone())));
        assert_eq!(remote.call::<String>("revision", json!([]))?, "revision");
        drop(remote);
        assert!(normal.join().unwrap().is_err());
        Ok(())
    }
}
