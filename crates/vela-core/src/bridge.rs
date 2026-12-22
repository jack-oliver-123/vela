use crate::{Core, VERSION};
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

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BatchAction {
    Read,
    Start {
        nodes: Vec<crate::task_graph::TaskGraphNode>,
        parallel: usize,
    },
    Retry {
        run: String,
        revision: u64,
        node: String,
    },
}

impl Core {
    fn batch_action(
        self: &Arc<Self>,
        action: BatchAction,
    ) -> Result<Option<crate::verification_batch::VerificationBatch>> {
        match action {
            BatchAction::Read => self.verification_batch(),
            BatchAction::Start { nodes, parallel } => {
                self.run_verification_batch(nodes, parallel).map(Some)
            }
            BatchAction::Retry {
                run,
                revision,
                node,
            } => self
                .retry_verification_batch(&run, revision, node)
                .map(Some),
        }
    }
}

// WSL acknowledges verification once scheduled. Local callers wait for its result.
fn schedule_verify(core: &Arc<Core>, task: String, tier: String) -> Result<()> {
    core.task(&task)?;
    let worker = core.clone();
    std::thread::spawn(move || {
        if let Err(error) = crate::verify(worker.clone(), task.clone(), tier) {
            if let Err(record) =
                worker.event(&task, "verify.error", json!({"reason":error.to_string()}))
            {
                eprintln!("无法保存验收失败：{record}");
            }
        }
    });
    Ok(())
}

macro_rules! invoke_core {
    (local verify, $core:ident, $method:ident, $task:expr, $tier:expr) => {
        crate::verify($core.clone(), $task, $tier)
    };
    (server verify, $core:ident, $method:ident, $task:expr, $tier:expr) => {
        schedule_verify($core, $task, $tier)
    };
    ($side:ident plain, $core:ident, $method:ident) => {
        Ok::<_, anyhow::Error>($core.$method())
    };
    ($side:ident, $core:ident, $method:ident $(, $arg:expr)*) => {
        $core.$method($($arg),*)
    };
}

macro_rules! wire_name {
    ($method:ident) => {
        stringify!($method)
    };
    ($method:ident $alias:literal) => {
        $alias
    };
}

macro_rules! budget {
    () => {
        CALL_TIMEOUT
    };
    ($secs:literal) => {
        Duration::from_secs($secs)
    };
}

macro_rules! bridge_operations {
    (remote { $($domain:ident {
        $([$($cmd:ident)?] $method:ident ($($arg:ident: $input:ty => $owned:ty $(; $convert:ident)?),*) -> $output:ty
            $(, mode $kind:ident)? $(, wire $alias:literal)? $(, timeout $secs:literal)?;)*
    })* }
    local { $($group:ident ($reason:literal $(, $platform:meta, $unsupported:literal)?) {
        $([$command:ident] $local:ident ($($param:ident: $ty:ty => $transport:ty $(; $adapt:ident)?),*) -> $result:ty;)*
    })* }) => {
        impl Endpoint {
            $($(pub fn $method(&self, $($arg: $input),*) -> Result<$output> {
                match self {
                    Self::Local(core) => invoke_core!(local $($kind)?, core, $method $(, $arg)*),
                    Self::Wsl(remote) => remote.call_with_timeout(
                        wire_name!($method $($alias)?), json!(($($arg,)*)), budget!($($secs)?)
                    ),
                }
            })*)*
        }

        $(
        $(#[cfg($platform)])?
        impl Endpoint {
            $(pub fn $local(&self, $($param: $ty),*) -> Result<$result> {
                match self {
                    Self::Local(core) => core.$local($($param),*),
                    Self::Wsl(_) => bail!($reason),
                }
            })*
        }
        )*

        #[deny(unreachable_patterns)]
        fn dispatch(core: &Arc<Core>, request: Value) -> Result<Value> {
            use std::borrow::Borrow;
            let (method, args): (String, Value) = serde_json::from_value(request)?;
            match method.as_str() {
                $($(wire_name!($method $($alias)?) => {
                    let ($($arg,)*): ($($owned,)*) = serde_json::from_value(args)?;
                    let result = invoke_core!(server $($kind)?, core, $method $(, $arg $(.$convert())? )*)?;
                    Ok(serde_json::to_value(result)?)
                })*)*
                _ => bail!("不支持的核心操作"),
            }
        }

        #[cfg(test)]
        const WIRE_OPERATIONS: &[(&str, Duration)] = &[
            $($((wire_name!($method $($alias)?), budget!($($secs)?)),)*)*
        ];
    };
}

crate::operation_catalog!(bridge_operations);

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

    #[test]
    fn catalog_preserves_wire_names_and_local_boundaries() -> Result<()> {
        let home = tempfile::tempdir()?;
        let core = Core::open(home.path().into())?;
        let endpoint = Endpoint::Local(core.clone());
        assert_eq!(
            dispatch(&core, json!(["revision", null]))?,
            endpoint.revision()?
        );
        assert_eq!(
            dispatch(&core, json!(["templates", null]))?,
            json!(endpoint.mcp_templates()?)
        );
        assert!(endpoint.batch_action(BatchAction::Read)?.is_none());
        for name in [
            "mcp_templates",
            "batch_action",
            "verification_batch",
            "terminal_open",
        ] {
            assert_eq!(
                dispatch(&core, json!([name, null]))
                    .unwrap_err()
                    .to_string(),
                "不支持的核心操作"
            );
        }
        // Invalid tasks must fail before a remote verification worker is started.
        let error = dispatch(&core, json!(["verify", ["missing", "quick"]])).unwrap_err();
        assert_eq!(
            error.to_string(),
            core.task("missing").err().unwrap().to_string()
        );
        Ok(())
    }

    #[cfg(not(windows))]
    #[test]
    fn local_only_calls_leave_the_remote_channel_untouched() -> Result<()> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let endpoint = Endpoint::Wsl(Remote {
            channel: Mutex::new(Some(client)),
        });
        let mut server = Channel::new(listener.accept()?.0, [7; 32])?;
        let worker = std::thread::spawn(move || -> Result<()> {
            assert_eq!(server.read()?, json!(["templates", null]));
            server.send(&json!({"result": []}))?;
            assert_eq!(
                server.read()?,
                json!(["evidence", ["task", "run", 2, "log"]])
            );
            server.send(&json!({"result": "ok"}))
        });
        let error = endpoint.batch_action(BatchAction::Read).err().unwrap();
        assert_eq!(error.to_string(), "批量验收仅支持本地工作树");
        assert!(endpoint.mcp_templates()?.is_empty());
        assert_eq!(endpoint.evidence("task", "run", 2, "log")?, "ok");
        worker.join().unwrap()
    }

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
        let call_timeout = |name: &str| {
            WIRE_OPERATIONS
                .iter()
                .find(|(method, _)| *method == name)
                .unwrap()
                .1
        };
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
