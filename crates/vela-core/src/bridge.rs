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
            ensure!(!duration.is_zero(), "WSL 握手读取超时");
            self.stream.set_read_timeout(Some(duration))?;
            match self.stream.read(remaining) {
                Ok(0) => bail!("WSL 握手已断开"),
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
    #[cfg(windows)]
    child: std::process::Child,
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
        // Local encoding failure writes no bytes and must not drop a healthy connection.
        let request = encode_frame(&json!([method, args]), LIMIT)?;
        let mut stored = self
            .channel
            .lock()
            .map_err(|_| anyhow::anyhow!("WSL 连接锁异常"))?;
        let mut channel = stored.take().context("WSL 已断开，请重新连接")?;
        channel
            .stream
            .set_read_timeout(Some(response_timeout(method)))?;
        channel.send_frame(&request)?;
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
                "events" => {
                    let (task, cursor): (String, i64) = serde_json::from_value(args)?;
                    Ok(serde_json::to_value(legacy_events(core, &task, cursor)?)?)
                }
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
    transcript_page(task: &str => String; borrow, cursor: i64 => i64) -> crate::TranscriptPage;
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
    // The original endpoint retains its return shape for small histories.
    // Large callers must use the existing transcript_page contract.
    pub fn events(&self, task: &str, cursor: i64) -> Result<Vec<Event>> {
        match self {
            Self::Local(core) => legacy_events(core, task, cursor),
            Self::Wsl(remote) => remote.call("events", json!([task, cursor])),
        }
    }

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

fn legacy_events(core: &Core, task: &str, cursor: i64) -> Result<Vec<Event>> {
    let page = core.transcript_page(task, cursor)?;
    ensure!(!page.has_more, "会话事件过多，请使用分页读取");
    Ok(page.events)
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
        channel.send_response(&response, LIMIT)?;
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
mod paged_reader_regression {
    use super::*;

    #[test]
    fn legacy_reads_reject_long_history_without_truncating_and_pages_resume() -> Result<()> {
        let home = tempfile::tempdir()?;
        let core = Core::open(home.path().to_owned())?;
        {
            let db = core.db()?;
            db.execute_batch(
                "INSERT INTO repositories(id,name,root_path,env_kind,created_at) VALUES('repo','fixture','fixture','windows',0);
                 INSERT INTO tasks(id,repo_id,mode,exec_mode,sandbox_tier,engine_id,title,state,created_at,updated_at)
                    VALUES('task','repo','vela','local','readOnly','fixture','test','WORKING',0,0);
                 INSERT INTO sessions(id,task_id,engine_id,created_at) VALUES('session-task','task','fixture',0);"
            )?;
            for index in 0..201 {
                crate::append(&db, "task", "message.delta", json!({"index":index}))?;
            }
        }
        let legacy = dispatch(&core, json!(["events", ["task", 0]])).unwrap_err();
        assert!(legacy.to_string().contains("请使用分页读取"));
        let first: crate::TranscriptPage =
            serde_json::from_value(dispatch(&core, json!(["transcript_page", ["task", 0]]))?)?;
        assert_eq!(first.events.len(), 200);
        assert!(first.has_more);
        let cursor = first.events.last().unwrap().seq;
        let suffix = dispatch(&core, json!(["events", ["task", cursor]]))?;
        assert_eq!(suffix.as_array().unwrap().len(), 1);
        assert_eq!(suffix[0]["data"]["index"], 200);
        Ok(())
    }
}
