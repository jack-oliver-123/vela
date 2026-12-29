use crate::{Core, VERSION};
use anyhow::{bail, ensure, Context, Result};
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    time::Duration,
};

const LIMIT: usize = 32 * 1024 * 1024;
const HANDSHAKE: Duration = Duration::from_secs(8);
/// Handshake frames are tiny (`["connect", VERSION, PROTOCOL]`). Cap the
/// pre-authentication allocation far below LIMIT so a local process that
/// wins the first connection cannot make the core allocate (or wait for)
/// a 32 MiB frame before proving it holds the key (issue #163).
const HANDSHAKE_LIMIT: usize = 4 * 1024;
/// Per-connection handshake budget inside the overall HANDSHAKE window: a
/// peer that connects and then stays silent (or drip-feeds bytes to keep
/// resetting a per-recv timeout) is dropped once this deadline passes, so
/// the legitimate client queued behind it still gets accepted in time.
const HANDSHAKE_ATTEMPT: Duration = Duration::from_secs(2);
/// Bound failed handshake attempts inside the window so a flood of garbage
/// connections cannot spin the accept loop for the whole window.
const HANDSHAKE_ATTEMPTS: usize = 128;
/// Read budget for ordinary bridge calls.
const CALL_TIMEOUT: Duration = Duration::from_secs(65);
/// Wire protocol revision. Requests carry an id and replies may arrive out
/// of order, so a peer speaking the old serial protocol must fail the
/// handshake instead of desyncing mid-session.
const PROTOCOL: u64 = 2;
/// Ordinary operations run on a bounded worker pool; stop/decide bypass it
/// so a long probe/archive/commit cannot block cancelling or approving.
const DISPATCH_WORKERS: usize = 8;
const DISPATCH_QUEUE: usize = 64;
/// How long an ordinary call may wait in the dispatch queue before the
/// server rejects it as busy without executing it (issue #312). Queue
/// wait used to count against the client's execution budget, so a pool
/// saturated by long operations made queued calls time out and
/// disconnect the whole endpoint — taking stop/decide down with it.
/// Now the client budget is this queue allowance plus the execution
/// budget, a call that starts gets its full execution budget, and a
/// call that never starts is answered explicitly (and safely
/// retryable, because it provably never ran) instead of hanging until
/// it kills the connection.
const DISPATCH_QUEUE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the server waits for already-accepted dispatch to finish
/// after the read side disconnects before exiting anyway (issue #311).
/// It covers the longest per-call client budget (`probe_mcp`: 30s queue
/// allowance + 210s execution, issue #312) plus margin, so any single
/// operation that would have completed inside its budget is not killed
/// mid-write by one call's timeout disconnecting the socket; a hung
/// dispatch still cannot hold the process forever.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(270);

fn signature(key: &[u8], counter: u64, data: &[u8]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC key");
    mac.update(&counter.to_be_bytes());
    mac.update(data);
    mac
}

fn send_frame(
    stream: &mut TcpStream,
    key: &[u8; 32],
    counter: &mut u64,
    value: &Value,
) -> Result<()> {
    let data = serde_json::to_vec(value)?;
    ensure!(data.len() <= LIMIT, "核心消息过大");
    let tag = signature(key, *counter, &data).finalize().into_bytes();
    stream.write_all(&(data.len() as u32).to_be_bytes())?;
    stream.write_all(&tag)?;
    stream.write_all(&data)?;
    *counter += 1;
    Ok(())
}

fn read_frame(stream: &mut TcpStream, key: &[u8; 32], counter: &mut u64) -> Result<Value> {
    read_frame_limited(stream, key, counter, LIMIT, None)
}

/// Read exactly `buf.len()` bytes before `deadline`. SO_RCVTIMEO is a
/// per-recv timeout, so a peer drip-feeding one byte at a time would keep
/// resetting it and hold the handshake far past its budget; recomputing
/// the timeout from the remaining time before every chunk makes the
/// deadline absolute (issue #163 review).
fn read_exact_by(
    stream: &mut TcpStream,
    buf: &mut [u8],
    deadline: std::time::Instant,
) -> Result<()> {
    let mut filled = 0;
    while filled < buf.len() {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        ensure!(!remaining.is_zero(), "WSL 握手超时");
        stream.set_read_timeout(Some(remaining))?;
        match stream.read(&mut buf[filled..]) {
            Ok(0) => bail!("WSL 连接已断开"),
            Ok(read) => filled += read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn read_frame_limited(
    stream: &mut TcpStream,
    key: &[u8; 32],
    counter: &mut u64,
    max_len: usize,
    deadline: Option<std::time::Instant>,
) -> Result<Value> {
    let read_exact = |stream: &mut TcpStream, buf: &mut [u8]| -> Result<()> {
        match deadline {
            Some(deadline) => read_exact_by(stream, buf, deadline),
            None => Ok(stream.read_exact(buf)?),
        }
    };
    let mut size = [0; 4];
    read_exact(stream, &mut size)?;
    let len = u32::from_be_bytes(size) as usize;
    ensure!(len <= max_len, "核心消息过大");
    let mut tag = [0; 32];
    read_exact(stream, &mut tag)?;
    let mut data = vec![0; len];
    read_exact(stream, &mut data)?;
    signature(key, *counter, &data)
        .verify_slice(&tag)
        .map_err(|_| anyhow::anyhow!("WSL 授权无效"))?;
    *counter += 1;
    Ok(serde_json::from_slice(&data)?)
}

/// One authenticated connection. Send and receive counters are independent
/// per direction, so frames may be sent and received concurrently and
/// replies may overtake each other; each direction still rejects replays.
struct Channel {
    stream: TcpStream,
    key: [u8; 32],
    send_counter: u64,
    recv_counter: u64,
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
            send_counter: 0,
            recv_counter: 0,
        })
    }

    fn send(&mut self, value: &Value) -> Result<()> {
        send_frame(&mut self.stream, &self.key, &mut self.send_counter, value)
    }

    fn read(&mut self) -> Result<Value> {
        read_frame(&mut self.stream, &self.key, &mut self.recv_counter)
    }

    /// Read one handshake frame with the small pre-authentication cap,
    /// completing before `deadline` even if the peer drip-feeds bytes.
    fn read_handshake_by(&mut self, deadline: std::time::Instant) -> Result<Value> {
        read_frame_limited(
            &mut self.stream,
            &self.key,
            &mut self.recv_counter,
            HANDSHAKE_LIMIT,
            Some(deadline),
        )
    }

    fn split(self) -> Result<(ChannelWriter, ChannelReader)> {
        let reader_stream = self.stream.try_clone()?;
        Ok((
            ChannelWriter {
                stream: self.stream,
                key: self.key,
                counter: self.send_counter,
                broken: false,
            },
            ChannelReader {
                stream: reader_stream,
                key: self.key,
                counter: self.recv_counter,
            },
        ))
    }
}

/// Clear the handshake timeouts once the authenticated session starts.
/// The read side was already cleared at every session entry point, but
/// the 8-second write timeout leaked into the session (issue #182): a
/// large events/diff reply whose write stalled past it failed mid-frame,
/// desyncing the stream and killing the connection (and, through the
/// reader loop, the WSL core). Session liveness is bounded elsewhere:
/// the client enforces per-call budgets while waiting for replies and
/// disconnects explicitly on expiry, and that shutdown unblocks any
/// writer still parked in a stalled write.
fn enter_session(stream: &TcpStream) -> Result<()> {
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    Ok(())
}

struct ChannelWriter {
    stream: TcpStream,
    key: [u8; 32],
    counter: u64,
    /// Set once a write may have left a partial frame on the wire (or
    /// the writer lock was poisoned mid-send): the stream and its HMAC
    /// counter can no longer be trusted, so no further frame may ever
    /// be spliced onto it, even if shutting the socket down failed
    /// (issue #313).
    broken: bool,
}

impl ChannelWriter {
    fn send(&mut self, value: &Value) -> Result<()> {
        ensure!(!self.broken, "WSL 连接已断开");
        send_frame(&mut self.stream, &self.key, &mut self.counter, value)
    }
}

struct ChannelReader {
    stream: TcpStream,
    key: [u8; 32],
    counter: u64,
}

impl ChannelReader {
    fn read(&mut self) -> Result<Value> {
        read_frame(&mut self.stream, &self.key, &mut self.counter)
    }
}

pub enum Endpoint {
    Local(Arc<Core>),
    Wsl(Remote),
}

type PendingReply = mpsc::Sender<std::result::Result<Value, String>>;

struct RemoteInner {
    writer: Mutex<Option<ChannelWriter>>,
    /// Lock-free clone of the session socket. A writer parked in a
    /// stalled send holds the writer lock indefinitely now that the
    /// session has no write timeout (issue #182), so disconnect must be
    /// able to shut the socket down — unblocking that send — without
    /// first acquiring the lock it is stuck behind.
    socket: TcpStream,
    pending: Mutex<HashMap<u64, PendingReply>>,
    next_id: AtomicU64,
    disconnected: AtomicBool,
}

impl RemoteInner {
    /// Mark the endpoint disconnected, close the socket and fail every
    /// in-flight call. Nothing is resent: an interrupted operation may or
    /// may not have executed, so callers must reconnect and confirm state.
    fn disconnect(&self) {
        if self.disconnected.swap(true, Ordering::SeqCst) {
            return;
        }
        // Shut the socket down before touching the writer lock: this is
        // what unblocks a send stalled on a peer that stopped reading,
        // and that send is exactly what may be holding the lock.
        let _ = self.socket.shutdown(Shutdown::Both);
        if let Ok(mut pending) = self.pending.lock() {
            for (_, sender) in pending.drain() {
                let _ = sender.send(Err("WSL 连接中断，操作结果未知，请重新连接".to_string()));
            }
        }
        // Best-effort cleanup only. If a stalled writer still holds the
        // lock, the shutdown above makes its send fail and release it;
        // the disconnected flag keeps later calls from reusing the
        // writer that could not be taken here.
        if let Ok(mut writer) = self.writer.try_lock() {
            writer.take();
        }
    }
}

pub struct Remote {
    inner: Arc<RemoteInner>,
    #[cfg(windows)]
    child: std::process::Child,
}

impl Remote {
    #[cfg(all(not(windows), test))]
    fn new(channel: Channel) -> Result<Self> {
        Ok(Self {
            inner: spawn_reply_reader(channel)?,
        })
    }

    #[cfg(windows)]
    fn new(channel: Channel, mut child: std::process::Child) -> Result<Self> {
        match spawn_reply_reader(channel) {
            Ok(inner) => Ok(Self { inner, child }),
            Err(error) => {
                let _ = crate::workspace::terminate(&mut child);
                let _ = child.wait();
                Err(error)
            }
        }
    }

    fn call_with_timeout<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        args: Value,
        execution_timeout: Duration,
    ) -> Result<T> {
        self.call_with_budgets(method, args, execution_timeout, DISPATCH_QUEUE_TIMEOUT)
    }

    fn call_with_budgets<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        args: Value,
        execution_timeout: Duration,
        queue_timeout: Duration,
    ) -> Result<T> {
        // Ordinary calls may spend up to the queue allowance waiting for
        // a worker before their execution budget starts (issue #312);
        // bypass calls never queue, so they get no allowance.
        let timeout = client_budget(method, execution_timeout, queue_timeout);
        let inner = &self.inner;
        ensure!(
            !inner.disconnected.load(Ordering::SeqCst),
            "WSL 已断开，请重新连接"
        );
        let id = inner.next_id.fetch_add(1, Ordering::SeqCst);
        let (sender, receiver) = mpsc::channel();
        inner
            .pending
            .lock()
            .map_err(|_| anyhow::anyhow!("WSL 连接锁异常"))?
            .insert(id, sender);
        if inner.disconnected.load(Ordering::SeqCst) {
            if let Ok(mut pending) = inner.pending.lock() {
                pending.remove(&id);
            }
            bail!("WSL 已断开，请重新连接");
        }
        // The writer lock is held only while the frame is written, never
        // while waiting for the reply, so a long operation cannot block
        // stop/decide/revision behind it.
        let sent = {
            let mut writer = inner
                .writer
                .lock()
                .map_err(|_| anyhow::anyhow!("WSL 连接锁异常"))?;
            // A disconnect may have shut the socket down while this call
            // waited for the lock behind a stalled writer, without being
            // able to take the writer; never send on that socket.
            if inner.disconnected.load(Ordering::SeqCst) {
                Err(anyhow::anyhow!("WSL 已断开，请重新连接"))
            } else {
                match writer.as_mut() {
                    Some(writer) => writer.send(&json!([id, method, args])),
                    None => Err(anyhow::anyhow!("WSL 已断开，请重新连接")),
                }
            }
        };
        if let Err(error) = sent {
            if let Ok(mut pending) = inner.pending.lock() {
                pending.remove(&id);
            }
            inner.disconnect();
            return Err(error.context("WSL 连接中断，操作结果未知，请重新连接"));
        }
        let reply = match receiver.recv_timeout(timeout) {
            Ok(Ok(reply)) => reply,
            Ok(Err(message)) => bail!("{message}"),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(mut pending) = inner.pending.lock() {
                    pending.remove(&id);
                }
                // A reply arriving after its budget (queue allowance
                // plus execution budget for pooled calls) means the
                // core is stuck or desynced; keep the established
                // semantics: disconnect explicitly and never resend.
                // A merely saturated pool no longer lands here: queued
                // calls are answered busy-unexecuted at the queue
                // deadline instead (issue #312).
                inner.disconnect();
                bail!(
                    "WSL 操作 {method} 超过 {} 秒未返回，连接已断开、操作结果未知，请重新连接后确认状态，不要直接重发",
                    timeout.as_secs()
                );
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                bail!("WSL 连接中断，操作结果未知，请重新连接")
            }
        };
        if let Some(error) = reply["error"].as_str() {
            bail!("{error}");
        }
        Ok(serde_json::from_value(reply["result"].clone())?)
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.inner.disconnect();
        #[cfg(windows)]
        {
            let _ = crate::workspace::terminate(&mut self.child);
            let _ = self.child.wait();
        }
    }
}

/// Own the read half: match replies to waiting calls by request id. Any
/// transport or framing failure disconnects the endpoint and fails all
/// pending calls instead of leaving them to time out one by one.
#[cfg(any(windows, test))]
fn spawn_reply_reader(channel: Channel) -> Result<Arc<RemoteInner>> {
    let (writer, mut reader) = channel.split()?;
    // The cloned halves share one socket, so this clears the handshake
    // timeouts for both directions (issue #182).
    enter_session(&writer.stream)?;
    let socket = writer.stream.try_clone()?;
    let inner = Arc::new(RemoteInner {
        writer: Mutex::new(Some(writer)),
        socket,
        pending: Mutex::new(HashMap::new()),
        next_id: AtomicU64::new(0),
        disconnected: AtomicBool::new(false),
    });
    let worker = inner.clone();
    std::thread::spawn(move || loop {
        match reader.read() {
            Ok(reply) => {
                let Some(id) = reply["id"].as_u64() else {
                    worker.disconnect();
                    break;
                };
                let sender = worker
                    .pending
                    .lock()
                    .ok()
                    .and_then(|mut pending| pending.remove(&id));
                if let Some(sender) = sender {
                    let _ = sender.send(Ok(reply));
                }
                // A reply with no waiter belongs to a call that already
                // timed out and disconnected; drop it.
            }
            Err(_) => {
                worker.disconnect();
                break;
            }
        }
    });
    Ok(inner)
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
    pub(crate) fn batch_action(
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
    /// Whether calls cross the WSL bridge instead of running in-process.
    /// Pollers use this to avoid high-frequency remote traffic (issue #157).
    pub fn is_wsl(&self) -> bool {
        matches!(self, Self::Wsl(_))
    }

    pub fn disconnected(&self) -> bool {
        match self {
            Self::Local(_) => false,
            Self::Wsl(remote) => remote.inner.disconnected.load(Ordering::SeqCst),
        }
    }
}

fn accept_client(listener: TcpListener, key: [u8; 32]) -> Result<Channel> {
    accept_client_within(listener, key, HANDSHAKE, HANDSHAKE_ATTEMPT)
}

/// Accept the one authenticated client inside the handshake window. The
/// port is random but enumerable on loopback, so any local process can win
/// the first connection: a failed handshake (disconnect, garbage frame,
/// bad HMAC, wrong version, or a peer that stays silent past its
/// per-attempt budget) drops only that connection and keeps accepting
/// until the window or the attempt cap runs out, instead of killing the
/// core before the legitimate client connects (issue #163). Authentication
/// is unchanged: only a peer holding the key can produce the expected
/// reply, and pre-auth frames are capped at HANDSHAKE_LIMIT.
fn accept_client_within(
    listener: TcpListener,
    key: [u8; 32],
    window: Duration,
    attempt: Duration,
) -> Result<Channel> {
    let start = std::time::Instant::now();
    let mut failures = 0usize;
    loop {
        let remaining = window.saturating_sub(start.elapsed());
        ensure!(!remaining.is_zero(), "WSL 连接超时");
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20).min(remaining));
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        // Winsock inherits the listener's nonblocking mode. Framed reads
        // must wait for the peer, subject to the handshake timeout.
        let budget = remaining.min(attempt);
        let deadline = std::time::Instant::now() + budget;
        let handshake = (|| -> Result<Channel> {
            stream.set_nonblocking(false)?;
            let mut channel = Channel::new(stream, key)?;
            channel.stream.set_write_timeout(Some(budget))?;
            channel.send(&json!(["hello", VERSION, PROTOCOL]))?;
            let reply = channel.read_handshake_by(deadline)?;
            ensure!(
                reply == json!(["connect", VERSION, PROTOCOL]),
                "核心版本不一致"
            );
            // Handshake done: the per-attempt budget must not leak into
            // the session, or a slow large reply write dies at 8 seconds
            // (issue #182).
            enter_session(&channel.stream)?;
            Ok(channel)
        })();
        match handshake {
            Ok(channel) => return Ok(channel),
            Err(_) => {
                failures += 1;
                ensure!(failures < HANDSHAKE_ATTEMPTS, "WSL 握手失败次数过多");
            }
        }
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
    channel.send(&json!(["connected", VERSION, PROTOCOL]))?;
    serve_requests(channel, move |request| dispatch(&core, request))
}

fn send_reply(writer: &Mutex<ChannelWriter>, id: u64, result: Result<Value>) {
    let response = match result {
        Ok(result) => json!({"id": id, "result": result}),
        Err(error) => json!({"id": id, "error": format!("{error:#}")}),
    };
    let mut writer = match writer.lock() {
        Ok(writer) => writer,
        Err(poisoned) => {
            // A panic while a frame was being written poisoned the lock:
            // the stream may hold a partial frame and the counter state
            // is unknown. Recover the writer only to mark it broken and
            // shut the socket down — silently dropping this and every
            // later reply would leave the connection open but desynced,
            // with pending calls hanging until their budgets expire
            // (issue #313). The lock stays poisoned, so log only once.
            let mut writer = poisoned.into_inner();
            if !writer.broken {
                eprintln!(
                    "WSL 回复写入锁异常（id {id}），连接已断开、未完成操作结果未知，请重新连接后确认状态"
                );
            }
            writer.broken = true;
            let _ = writer.stream.shutdown(Shutdown::Both);
            return;
        }
    };
    if writer.broken {
        // Already logged and shut down when the stream broke; never
        // splice another frame onto a possibly partial one, and do not
        // log again for every reply drained afterwards.
        return;
    }
    if let Err(error) = writer.send(&response) {
        // Oversize replies fail before any byte is written; answer
        // with a small error frame instead of leaving the caller to
        // hang until its budget expires and disconnects everything.
        // Any other failure may have written a partial frame, so the
        // stream (and its HMAC counters) is desynced for good: mark it
        // broken and shut the socket down so the reader loop ends and
        // the client reconnects, instead of queueing further replies
        // onto a corrupt stream (issues #182, #313). The broken mark
        // also covers shutdown itself failing.
        let oversize = serde_json::to_vec(&response).is_ok_and(|data| data.len() > LIMIT);
        if oversize {
            if let Err(error) = writer.send(&json!({"id": id, "error": "核心消息过大"})) {
                eprintln!(
                    "WSL 超大回复的错误帧写入失败（id {id}）：{error:#}，连接已断开、未完成操作结果未知，请重新连接后确认状态"
                );
                writer.broken = true;
                let _ = writer.stream.shutdown(Shutdown::Both);
            }
        } else {
            eprintln!(
                "WSL 回复写入失败（id {id}）：{error:#}，连接已断开、未完成操作结果未知，请重新连接后确认状态"
            );
            writer.broken = true;
            let _ = writer.stream.shutdown(Shutdown::Both);
        }
    }
}

/// Operations dispatched immediately instead of through the bounded pool:
/// stop/decide so cancelling or approving never waits behind a long
/// operation, and revision so the desktop watcher / frontend poll (issue
/// #157) neither queues behind long operations nor gets a busy error (or
/// waits out its budget and disconnects the endpoint) when the pool is
/// saturated. Revision is a single atomic load on the core, so serving it
/// out of band cannot starve ordinary work.
fn bypasses_dispatch_pool(method: &str) -> bool {
    matches!(
        method,
        "stop" | "decide" | "decide_builtin_chat" | "revision"
    )
}

/// Total client wait for one call: pooled calls get the queue allowance
/// on top of their execution budget so queueing behind long operations
/// cannot eat the budget the operation itself needs (issue #312);
/// bypass calls are dispatched immediately and get none.
fn client_budget(method: &str, execution_timeout: Duration, queue_timeout: Duration) -> Duration {
    if bypasses_dispatch_pool(method) {
        execution_timeout
    } else {
        execution_timeout + queue_timeout
    }
}

/// Count of accepted-but-unfinished dispatch (queued, running on the
/// pool, or running on a bypass thread). The guard decrements on drop,
/// including panic unwinding and queued items dropped with the queue, so
/// the drain wait below can never be wedged by a dead worker holding a
/// count it will never release.
struct InFlight {
    remaining: Mutex<usize>,
    empty: Condvar,
}

struct InFlightGuard(Arc<InFlight>);

impl InFlight {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            remaining: Mutex::new(0),
            empty: Condvar::new(),
        })
    }

    fn begin(self: &Arc<Self>) -> InFlightGuard {
        *self
            .remaining
            .lock()
            .unwrap_or_else(|error| error.into_inner()) += 1;
        InFlightGuard(self.clone())
    }

    /// Wait until every accepted dispatch has finished or `timeout`
    /// passes; returns how many were still unfinished at the deadline.
    fn wait_empty(&self, timeout: Duration) -> usize {
        let deadline = std::time::Instant::now() + timeout;
        let mut remaining = self
            .remaining
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        while *remaining > 0 {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            let (guard, _) = self
                .empty
                .wait_timeout(remaining, left)
                .unwrap_or_else(|error| error.into_inner());
            remaining = guard;
        }
        *remaining
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut remaining = self
            .0
            .remaining
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *remaining = remaining.saturating_sub(1);
        if *remaining == 0 {
            self.0.empty.notify_all();
        }
    }
}

/// One ordinary call waiting for a dispatch worker, with the deadline
/// after which it must be rejected unexecuted instead of starting late
/// (issue #312).
struct QueuedDispatch {
    id: u64,
    request: Value,
    guard: InFlightGuard,
    deadline: std::time::Instant,
}

enum EnqueueError {
    /// Queue at capacity: answer busy immediately, as before.
    Full(QueuedDispatch),
    /// No worker will ever run it (queue closed or every worker dead):
    /// the serve loop ends instead of queueing work nobody will run.
    Stopped(QueuedDispatch),
}

/// Bounded FIFO for ordinary dispatch with a per-entry queue deadline.
/// A plain `sync_channel` cannot remove an entry that waited too long,
/// so expiry needs the queue itself: the reaper and the workers take
/// entries under the same lock, which makes "rejected unexecuted" and
/// "started" mutually exclusive — an entry answered busy at its
/// deadline can never also be dispatched afterwards.
struct DispatchQueue {
    state: Mutex<DispatchQueueState>,
    changed: Condvar,
}

struct DispatchQueueState {
    pending: VecDeque<QueuedDispatch>,
    /// Read side ended: no new entries, no deadline expiry (accepted
    /// queued work drains to completion, issue #311), workers exit
    /// once the queue is empty.
    closed: bool,
    workers_alive: usize,
}

impl DispatchQueue {
    fn new(workers: usize) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(DispatchQueueState {
                pending: VecDeque::new(),
                closed: false,
                workers_alive: workers,
            }),
            changed: Condvar::new(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, DispatchQueueState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn enqueue(&self, entry: QueuedDispatch) -> std::result::Result<(), EnqueueError> {
        let mut state = self.lock();
        if state.closed || state.workers_alive == 0 {
            return Err(EnqueueError::Stopped(entry));
        }
        if state.pending.len() >= DISPATCH_QUEUE {
            return Err(EnqueueError::Full(entry));
        }
        state.pending.push_back(entry);
        self.changed.notify_all();
        Ok(())
    }

    fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    /// Next entry for a worker, waiting while the queue is empty and
    /// open. `None` once closed and drained. The flag marks an entry
    /// whose queue deadline already passed while still open: the
    /// worker must answer it busy-unexecuted instead of starting it
    /// late, closing the race where a worker wins the lock just after
    /// the deadline but before the reaper. Once closed (draining),
    /// entries always run.
    fn next(&self) -> Option<(QueuedDispatch, bool)> {
        let mut state = self.lock();
        loop {
            if let Some(entry) = state.pending.pop_front() {
                let expired = !state.closed && entry.deadline <= std::time::Instant::now();
                // The earliest deadline may have moved; wake the reaper.
                self.changed.notify_all();
                return Some((entry, expired));
            }
            if state.closed {
                return None;
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(|error| error.into_inner());
        }
    }

    /// Reject entries that waited past their deadline without starting,
    /// until the queue closes. Expiry stops at close: after a
    /// disconnect, accepted queued work must drain to completion
    /// (issue #311), not be rejected for crossing a deadline the
    /// client can no longer hear about anyway.
    fn run_reaper(&self, writer: &Mutex<ChannelWriter>) {
        loop {
            let expired = {
                let mut state = self.lock();
                loop {
                    if state.closed || state.workers_alive == 0 {
                        return;
                    }
                    let now = std::time::Instant::now();
                    // FIFO with one shared queue timeout: deadlines are
                    // non-decreasing, so only the front can be earliest.
                    let mut expired = Vec::new();
                    while state
                        .pending
                        .front()
                        .is_some_and(|entry| entry.deadline <= now)
                    {
                        expired.push(state.pending.pop_front().expect("front checked"));
                    }
                    if !expired.is_empty() {
                        break expired;
                    }
                    let wait = state
                        .pending
                        .front()
                        .map(|entry| entry.deadline.saturating_duration_since(now));
                    state = match wait {
                        Some(wait) => {
                            self.changed
                                .wait_timeout(state, wait)
                                .unwrap_or_else(|error| error.into_inner())
                                .0
                        }
                        None => self
                            .changed
                            .wait(state)
                            .unwrap_or_else(|error| error.into_inner()),
                    };
                }
            };
            for entry in expired {
                send_reply(
                    writer,
                    entry.id,
                    Err(anyhow::anyhow!(
                        "WSL 核心繁忙，操作排队超时未执行，请稍后重试"
                    )),
                );
                drop(entry.guard);
            }
        }
    }

    /// A worker exited (normally once closed and drained, or by
    /// panicking). When the last one goes, queued entries can never
    /// run: answer them unexecuted and release their in-flight counts
    /// instead of wedging the disconnect drain on work nobody will do.
    fn worker_exited(&self, writer: &Mutex<ChannelWriter>) {
        let orphaned = {
            let mut state = self.lock();
            state.workers_alive = state.workers_alive.saturating_sub(1);
            let orphaned = if state.workers_alive == 0 {
                state.pending.drain(..).collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            self.changed.notify_all();
            orphaned
        };
        for entry in orphaned {
            send_reply(
                writer,
                entry.id,
                Err(anyhow::anyhow!("WSL 核心调度已停止，操作未执行")),
            );
            drop(entry.guard);
        }
    }
}

/// Decrements the queue's live-worker count however the worker thread
/// ends, including a dispatch panic unwinding through it.
struct WorkerAlive {
    queue: Arc<DispatchQueue>,
    writer: Arc<Mutex<ChannelWriter>>,
}

impl Drop for WorkerAlive {
    fn drop(&mut self) {
        self.queue.worker_exited(&self.writer);
    }
}

/// Serve one authenticated connection concurrently. Ordinary operations run
/// on a bounded worker pool with a bounded queue (overflow is an explicit
/// busy error, never unbounded threads or silent queueing, and an entry
/// that waits past the queue deadline is rejected unexecuted, issue
/// #312); stop/decide and revision bypass the pool (see
/// `bypasses_dispatch_pool`). Replies carry the request id and may
/// overtake each other.
///
/// When the read side disconnects or a request frame is malformed, no new
/// requests are accepted, but dispatch already accepted — queued, running,
/// or on a bypass thread — is given a bounded window to finish before
/// returning (and the process exiting) instead of being killed mid-write
/// by another call's timeout disconnect (issue #311).
fn serve_requests<F>(channel: Channel, dispatch: F) -> Result<()>
where
    F: Fn(Value) -> Result<Value> + Send + Sync + 'static,
{
    serve_requests_with_drain(channel, dispatch, DRAIN_TIMEOUT, DISPATCH_QUEUE_TIMEOUT)
}

fn serve_requests_with_drain<F>(
    channel: Channel,
    dispatch: F,
    drain_timeout: Duration,
    queue_timeout: Duration,
) -> Result<()>
where
    F: Fn(Value) -> Result<Value> + Send + Sync + 'static,
{
    let (writer, mut reader) = channel.split()?;
    // The cloned halves share one socket, so this clears the handshake
    // timeouts for both directions (issue #182).
    enter_session(&writer.stream)?;
    let writer = Arc::new(Mutex::new(writer));
    let dispatch = Arc::new(dispatch);
    let in_flight = InFlight::new();
    let queue = DispatchQueue::new(DISPATCH_WORKERS);
    for _ in 0..DISPATCH_WORKERS {
        let queue = queue.clone();
        let writer = writer.clone();
        let dispatch = dispatch.clone();
        std::thread::spawn(move || {
            let _alive = WorkerAlive {
                queue: queue.clone(),
                writer: writer.clone(),
            };
            while let Some((entry, expired)) = queue.next() {
                if expired {
                    send_reply(
                        &writer,
                        entry.id,
                        Err(anyhow::anyhow!(
                            "WSL 核心繁忙，操作排队超时未执行，请稍后重试"
                        )),
                    );
                } else {
                    let result = dispatch(entry.request);
                    send_reply(&writer, entry.id, result);
                }
                drop(entry.guard);
            }
        });
    }
    // Reject queued calls that wait past the queue deadline instead of
    // letting them start late or hang until the client disconnects
    // everything (issue #312).
    {
        let queue = queue.clone();
        let writer = writer.clone();
        std::thread::spawn(move || queue.run_reaper(&writer));
    }
    let outcome = loop {
        let request = match reader.read() {
            Ok(request) => request,
            Err(error) => break Err(error),
        };
        let (id, method, args): (u64, String, Value) =
            match serde_json::from_value(request).context("WSL 请求格式无效") {
                Ok(parsed) => parsed,
                Err(error) => break Err(error),
            };
        let request = json!([method, args]);
        let guard = in_flight.begin();
        if bypasses_dispatch_pool(&method) {
            let writer = writer.clone();
            let dispatch = dispatch.clone();
            std::thread::spawn(move || {
                let result = dispatch(request);
                send_reply(&writer, id, result);
                drop(guard);
            });
        } else {
            let entry = QueuedDispatch {
                id,
                request,
                guard,
                deadline: std::time::Instant::now() + queue_timeout,
            };
            match queue.enqueue(entry) {
                Ok(()) => {}
                Err(EnqueueError::Full(entry)) => {
                    drop(entry.guard);
                    send_reply(
                        &writer,
                        entry.id,
                        Err(anyhow::anyhow!("WSL 核心繁忙，请稍后重试")),
                    );
                }
                Err(EnqueueError::Stopped(entry)) => {
                    drop(entry.guard);
                    break Err(anyhow::anyhow!("WSL 核心调度已停止"));
                }
            }
        }
    };
    // Stop accepting (the loop above has ended) and let accepted dispatch
    // finish within the bound. Closing the queue stops deadline expiry
    // so queued work drains to completion, and lets workers exit once
    // it is empty instead of parking.
    queue.close();
    let remaining = in_flight.wait_empty(drain_timeout);
    if remaining > 0 {
        eprintln!(
            "WSL 连接断开后等待 {drain_timeout:?} 仍有 {remaining} 个已接受操作未完成，进程退出，未完成操作结果未知"
        );
    }
    outcome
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
        // Doctor runs on the current endpoint's core (issue #152): the
        // WSL dispatch path must report the WSL core's home, never the
        // Windows local home.
        let report = dispatch(&core, json!(["doctor", null]))?;
        assert_eq!(report, endpoint.doctor()?);
        assert_eq!(
            report["home"].as_str(),
            Some(home.path().to_string_lossy().as_ref())
        );
        assert!(endpoint.batch_action(BatchAction::Read)?.is_none());
        for name in [
            "mcp_templates",
            "batch_action",
            "verification_batch",
            "terminal_open",
            "terminal_resize",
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
        let endpoint = Endpoint::Wsl(Remote::new(client)?);
        let mut server = Channel::new(listener.accept()?.0, [7; 32])?;
        let worker = std::thread::spawn(move || -> Result<()> {
            let request = server.read()?;
            assert_eq!(request[1], "templates");
            server.send(&json!({"id": request[0], "result": []}))?;
            let request = server.read()?;
            assert_eq!(request[1], "evidence");
            assert_eq!(request[2], json!(["task", "run", 2, "log"]));
            server.send(&json!({"id": request[0], "result": "ok"}))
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
                false,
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
        assert_eq!(probe.read()?, json!(["hello", VERSION, PROTOCOL]));
        drop(probe);
        let mut client = Channel::new(TcpStream::connect(address)?, [7; 32])?;
        assert_eq!(client.read()?, json!(["hello", VERSION, PROTOCOL]));
        client.send(&json!(["connect", VERSION, PROTOCOL]))?;
        let mut server = worker.join().unwrap()?;
        server.send(&json!("connected"))?;
        assert_eq!(client.read()?, "connected");
        Ok(())
    }

    #[test]
    fn failed_handshakes_do_not_consume_the_bridge_listener() -> Result<()> {
        // Issue #163: any local process can win the first connection to
        // the enumerable loopback port. Garbage frames, a bad HMAC, an
        // oversize pre-auth frame header and a wrong-version reply must
        // drop only that connection; the legitimate client queued behind
        // them still connects inside the window.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let worker = std::thread::spawn(move || accept_client(listener, [7; 32]));
        let mut attackers = Vec::new();
        // Garbage frame: plausible header, zero tag, wrong HMAC.
        let mut garbage = TcpStream::connect(address)?;
        garbage.write_all(&2u32.to_be_bytes())?;
        garbage.write_all(&[0; 32])?;
        garbage.write_all(b"hi")?;
        attackers.push(garbage);
        // Oversize pre-auth header with no body: rejected from the header
        // alone, without allocating or waiting for the declared frame.
        let mut oversize = TcpStream::connect(address)?;
        oversize.write_all(&((HANDSHAKE_LIMIT + 1) as u32).to_be_bytes())?;
        attackers.push(oversize);
        // Authenticated but wrong version/protocol.
        let mut wrong_version = Channel::new(TcpStream::connect(address)?, [7; 32])?;
        assert_eq!(wrong_version.read()?, json!(["hello", VERSION, PROTOCOL]));
        wrong_version.send(&json!(["connect", "0.0.0", 999]))?;
        // Legitimate client behind the failed attempts.
        let mut client = Channel::new(TcpStream::connect(address)?, [7; 32])?;
        assert_eq!(client.read()?, json!(["hello", VERSION, PROTOCOL]));
        client.send(&json!(["connect", VERSION, PROTOCOL]))?;
        let mut server = worker.join().unwrap()?;
        server.send(&json!("connected"))?;
        assert_eq!(client.read()?, "connected");
        drop(attackers);
        Ok(())
    }

    #[test]
    fn silent_first_connection_is_dropped_for_the_legitimate_client() -> Result<()> {
        // A peer that connects and never answers must not hold the whole
        // handshake window: it is dropped after the per-attempt budget and
        // the legitimate client queued behind it is accepted.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let worker = std::thread::spawn(move || {
            accept_client_within(
                listener,
                [7; 32],
                Duration::from_secs(5),
                Duration::from_millis(100),
            )
        });
        let _silent = TcpStream::connect(address)?;
        let mut client = Channel::new(TcpStream::connect(address)?, [7; 32])?;
        assert_eq!(client.read()?, json!(["hello", VERSION, PROTOCOL]));
        client.send(&json!(["connect", VERSION, PROTOCOL]))?;
        let mut server = worker.join().unwrap()?;
        server.send(&json!("connected"))?;
        assert_eq!(client.read()?, "connected");
        Ok(())
    }

    #[test]
    fn drip_feeding_first_connection_is_dropped_for_the_legitimate_client() -> Result<()> {
        // SO_RCVTIMEO resets on every recv, so a peer sending one byte at
        // a time inside the per-attempt budget would hold the accept loop
        // far past it. The handshake read is deadline-based: the drip
        // feeder is dropped when the budget expires and the legitimate
        // client queued behind it is accepted promptly.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let worker = std::thread::spawn(move || {
            accept_client_within(
                listener,
                [7; 32],
                Duration::from_secs(10),
                Duration::from_millis(400),
            )
        });
        let mut drip = TcpStream::connect(address)?;
        let drip_thread = std::thread::spawn(move || {
            for _ in 0..80 {
                if drip.write_all(&[0]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let started = std::time::Instant::now();
        let mut client = Channel::new(TcpStream::connect(address)?, [7; 32])?;
        assert_eq!(client.read()?, json!(["hello", VERSION, PROTOCOL]));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "legitimate client waited {:?} behind the drip feeder",
            started.elapsed()
        );
        client.send(&json!(["connect", VERSION, PROTOCOL]))?;
        let mut server = worker.join().unwrap()?;
        server.send(&json!("connected"))?;
        assert_eq!(client.read()?, "connected");
        let _ = drip_thread.join();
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
        // Doctor hashes every registered profile file in the current
        // environment, so it gets a probe-class budget too (issue #152).
        assert!(call_timeout("doctor") > CALL_TIMEOUT);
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
                    if let Ok(request) = server.read() {
                        std::thread::sleep(delay);
                        let _ = server.send(&json!({"id": request[0], "result": "ok"}));
                        // Keep the connection open like the real core; the
                        // client reader treats EOF as a disconnect.
                        let _ = server.read();
                    }
                }
            }
        });
        Remote::new(client)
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
        // Zero queue allowance: this exercises the execution budget
        // alone, without waiting out the production queue deadline.
        let error = remote
            .call_with_budgets::<String>(
                "probe_engine",
                Value::Null,
                Duration::from_millis(50),
                Duration::ZERO,
            )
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

    #[cfg(not(windows))]
    #[test]
    fn disconnect_unblocks_a_writer_stalled_on_a_peer_that_stopped_reading() -> Result<()> {
        // The peer accepts but never reads, so a near-limit frame fills
        // the socket buffers and parks the writer inside send, holding
        // the writer lock with no session write timeout to rescue it
        // (issue #182). disconnect must still return promptly and the
        // stalled send must fail instead of hanging the endpoint.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let _peer = listener.accept()?.0;
        let remote = Arc::new(Remote::new(client)?);
        let stalled_remote = remote.clone();
        let stalled = std::thread::spawn(move || {
            stalled_remote.call_with_timeout::<String>(
                "events",
                json!("x".repeat(30 * 1024 * 1024)),
                Duration::from_secs(60),
            )
        });
        // Wait until the writer lock is actually held by the stalled
        // send; if the frame fit in the buffers this never happens and
        // the test fails loudly instead of passing vacuously.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let held_by_writer = remote.inner.writer.try_lock().is_err();
            if held_by_writer {
                break;
            }
            ensure!(
                std::time::Instant::now() < deadline,
                "writer never stalled; frame fit in socket buffers"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let disconnect_remote = remote.clone();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            disconnect_remote.inner.disconnect();
            let _ = done_tx.send(());
        });
        done_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| anyhow::anyhow!("disconnect blocked behind the stalled writer"))?;
        assert!(remote.inner.disconnected.load(Ordering::SeqCst));
        let error = stalled.join().unwrap().unwrap_err();
        assert!(format!("{error:#}").contains("连接中断"), "{error:#}");
        // Later calls fail fast on the disconnected flag instead of
        // queueing behind the writer lock or sending on the shut socket.
        let error = remote
            .call_with_timeout::<String>("revision", Value::Null, Duration::from_secs(5))
            .unwrap_err();
        assert!(format!("{error:#}").contains("已断开"), "{error:#}");
        Ok(())
    }

    #[cfg(not(windows))]
    #[test]
    fn concurrent_calls_do_not_block_each_other() -> Result<()> {
        // The first request's reply is delayed; a second call issued while
        // it is in flight must still be sent and answered first.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let (seen_tx, seen_rx) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                if let Ok(mut server) = Channel::new(stream, [7; 32]) {
                    if let Ok(slow) = server.read() {
                        let _ = seen_tx.send(());
                        if let Ok(fast) = server.read() {
                            let _ = server.send(&json!({"id": fast[0], "result": "fast"}));
                            std::thread::sleep(Duration::from_millis(300));
                            let _ = server.send(&json!({"id": slow[0], "result": "slow"}));
                        }
                    }
                }
            }
        });
        let remote = Arc::new(Remote::new(client)?);
        let slow_remote = remote.clone();
        let slow = std::thread::spawn(move || {
            slow_remote.call_with_timeout::<String>(
                "probe_engine",
                Value::Null,
                Duration::from_secs(5),
            )
        });
        seen_rx.recv_timeout(Duration::from_secs(5))?;
        let fast: String = remote.call_with_timeout("stop", Value::Null, Duration::from_secs(5))?;
        assert_eq!(fast, "fast");
        assert_eq!(slow.join().unwrap()?, "slow");
        Ok(())
    }

    #[test]
    fn dispatch_pool_bypass_covers_stop_decide_and_revision() {
        for method in ["stop", "decide", "decide_builtin_chat", "revision"] {
            assert!(bypasses_dispatch_pool(method), "{method}");
        }
        for method in ["archive", "tasks", "prompt", "probe_engine"] {
            assert!(!bypasses_dispatch_pool(method), "{method}");
        }
    }

    #[test]
    fn stop_bypasses_a_saturated_dispatch_pool() -> Result<()> {
        // Fill every ordinary worker and the whole queue with blocked
        // operations: the next ordinary call gets an explicit busy error,
        // while stop and revision (issue #157) are still dispatched
        // immediately instead of queueing behind the long operations.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let mut client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let server_stream = listener.accept()?.0;
        let server = std::thread::spawn(move || {
            let channel = Channel::new(server_stream, [7; 32])?;
            serve_requests(channel, move |request| {
                if request[0] == "stop" {
                    return Ok(json!("stopped"));
                }
                if request[0] == "revision" {
                    return Ok(json!(42));
                }
                let _ = entered_tx.send(());
                let _ = release_rx.lock().unwrap().recv();
                Ok(json!("slow"))
            })
        });
        for id in 0..DISPATCH_WORKERS {
            client.send(&json!([id, "probe_engine", null]))?;
        }
        for _ in 0..DISPATCH_WORKERS {
            entered_rx.recv_timeout(Duration::from_secs(5))?;
        }
        for id in DISPATCH_WORKERS..DISPATCH_WORKERS + DISPATCH_QUEUE {
            client.send(&json!([id, "archive", null]))?;
        }
        client.send(&json!([1000, "archive", null]))?;
        let busy = client.read()?;
        assert_eq!(busy["id"], 1000);
        assert!(busy["error"].as_str().unwrap().contains("繁忙"), "{busy}");
        client.send(&json!([1001, "stop", null]))?;
        let stopped = client.read()?;
        assert_eq!(stopped["id"], 1001);
        assert_eq!(stopped["result"], "stopped");
        client.send(&json!([1002, "revision", null]))?;
        let revision = client.read()?;
        assert_eq!(revision["id"], 1002);
        assert_eq!(revision["result"], 42);
        for _ in 0..DISPATCH_WORKERS + DISPATCH_QUEUE {
            release_tx.send(())?;
        }
        let mut ids = Vec::new();
        for _ in 0..DISPATCH_WORKERS + DISPATCH_QUEUE {
            let reply = client.read()?;
            assert_eq!(reply["result"], "slow");
            ids.push(reply["id"].as_u64().unwrap());
        }
        ids.sort_unstable();
        assert_eq!(
            ids,
            (0..(DISPATCH_WORKERS + DISPATCH_QUEUE) as u64).collect::<Vec<_>>()
        );
        drop(client);
        let _ = server.join();
        Ok(())
    }

    fn serve_in_background<F>(
        drain_timeout: Duration,
        dispatch: F,
    ) -> Result<(Channel, mpsc::Receiver<std::result::Result<(), String>>)>
    where
        F: Fn(Value) -> Result<Value> + Send + Sync + 'static,
    {
        serve_in_background_with_queue(drain_timeout, DISPATCH_QUEUE_TIMEOUT, dispatch)
    }

    fn serve_in_background_with_queue<F>(
        drain_timeout: Duration,
        queue_timeout: Duration,
        dispatch: F,
    ) -> Result<(Channel, mpsc::Receiver<std::result::Result<(), String>>)>
    where
        F: Fn(Value) -> Result<Value> + Send + Sync + 'static,
    {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let server_stream = listener.accept()?.0;
        let (done_tx, done_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let outcome = Channel::new(server_stream, [7; 32])
                .and_then(|channel| {
                    serve_requests_with_drain(channel, dispatch, drain_timeout, queue_timeout)
                })
                .map_err(|error| format!("{error:#}"));
            let _ = done_tx.send(outcome);
        });
        Ok((client, done_rx))
    }

    #[test]
    fn client_budget_adds_queue_allowance_only_for_pooled_calls() {
        // Issue #312: queue wait must not eat the execution budget, and
        // bypass calls never queue so they get no allowance.
        for method in ["tasks", "archive", "probe_engine", "probe_mcp"] {
            assert_eq!(
                client_budget(method, CALL_TIMEOUT, DISPATCH_QUEUE_TIMEOUT),
                CALL_TIMEOUT + DISPATCH_QUEUE_TIMEOUT,
                "{method}"
            );
        }
        for method in ["stop", "decide", "decide_builtin_chat", "revision"] {
            assert_eq!(
                client_budget(method, CALL_TIMEOUT, DISPATCH_QUEUE_TIMEOUT),
                CALL_TIMEOUT,
                "{method}"
            );
        }
    }

    #[test]
    fn queued_dispatch_expires_unexecuted_and_connection_stays_usable() -> Result<()> {
        // Issue #312: with every worker occupied by long operations, a
        // queued ordinary call used to wait out its whole client budget
        // and then disconnect the endpoint (stop/decide included). It
        // must instead be answered busy-unexecuted at the queue
        // deadline, never run afterwards, and leave the connection —
        // and the bypass calls — usable.
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let queued_ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dispatch_queued_ran = queued_ran.clone();
        let (mut client, done_rx) = serve_in_background_with_queue(
            Duration::from_secs(30),
            Duration::from_millis(300),
            move |request| {
                match request[0].as_str() {
                    Some("stop") => return Ok(json!("stopped")),
                    Some("revision") => return Ok(json!(42)),
                    Some("prompt") => {
                        dispatch_queued_ran.fetch_add(1, Ordering::SeqCst);
                        return Ok(json!("queued ran"));
                    }
                    _ => {}
                }
                let _ = entered_tx.send(());
                let _ = release_rx.lock().unwrap().recv();
                Ok(json!("slow"))
            },
        )?;
        for id in 0..DISPATCH_WORKERS {
            client.send(&json!([id, "archive", null]))?;
        }
        for _ in 0..DISPATCH_WORKERS {
            entered_rx.recv_timeout(Duration::from_secs(5))?;
        }
        client.send(&json!([100, "prompt", null]))?; // queued behind the pool
        let expired = client.read()?;
        assert_eq!(expired["id"], 100);
        let error = expired["error"].as_str().unwrap();
        assert!(error.contains("排队超时未执行"), "{expired}");
        // The connection and the bypass calls survive the saturation.
        client.send(&json!([101, "revision", null]))?;
        let revision = client.read()?;
        assert_eq!(revision["id"], 101);
        assert_eq!(revision["result"], 42);
        client.send(&json!([102, "stop", null]))?;
        let stopped = client.read()?;
        assert_eq!(stopped["id"], 102);
        assert_eq!(stopped["result"], "stopped");
        // Release the pool: the expired call must not run late.
        for _ in 0..DISPATCH_WORKERS {
            release_tx.send(())?;
        }
        for _ in 0..DISPATCH_WORKERS {
            let reply = client.read()?;
            assert_eq!(reply["result"], "slow", "{reply}");
        }
        assert_eq!(queued_ran.load(Ordering::SeqCst), 0);
        drop(client);
        let outcome = done_rx.recv_timeout(Duration::from_secs(5))?;
        assert!(outcome.is_err());
        Ok(())
    }

    #[test]
    fn queued_dispatch_is_not_expired_once_draining_after_disconnect() -> Result<()> {
        // Issue #312 meets #311: deadline expiry applies while the
        // client is connected. Once it disconnects, accepted queued
        // work drains to completion even if it crosses the queue
        // deadline during the drain.
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dispatch_completed = completed.clone();
        let (mut client, done_rx) = serve_in_background_with_queue(
            Duration::from_secs(30),
            Duration::from_millis(300),
            move |_| {
                let _ = entered_tx.send(());
                let _ = release_rx.lock().unwrap().recv();
                dispatch_completed.fetch_add(1, Ordering::SeqCst);
                Ok(json!("done"))
            },
        )?;
        for id in 0..DISPATCH_WORKERS {
            client.send(&json!([id, "archive", null]))?;
        }
        for _ in 0..DISPATCH_WORKERS {
            entered_rx.recv_timeout(Duration::from_secs(5))?;
        }
        client.send(&json!([100, "archive", null]))?; // queued behind the pool
        drop(client);
        // Well past the queue deadline: expiry must not reject it now.
        std::thread::sleep(Duration::from_millis(700));
        for _ in 0..DISPATCH_WORKERS + 1 {
            release_tx.send(())?;
        }
        let outcome = done_rx.recv_timeout(Duration::from_secs(5))?;
        assert!(outcome.is_err());
        assert_eq!(
            completed.load(Ordering::SeqCst),
            DISPATCH_WORKERS + 1,
            "queued dispatch drained to completion instead of expiring"
        );
        Ok(())
    }

    #[test]
    fn disconnect_drains_in_flight_queued_and_bypass_dispatch() -> Result<()> {
        // Issue #311: the client disconnecting (one call's timeout, app
        // exit) must not kill dispatch already accepted. Fill every
        // worker, queue one more ordinary call, start a bypass call, then
        // drop the client: the server must stay up until all of them —
        // including the queued one — have run to completion.
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dispatch_completed = completed.clone();
        let (mut client, done_rx) = serve_in_background(Duration::from_secs(30), move |_| {
            let _ = entered_tx.send(());
            let _ = release_rx.lock().unwrap().recv();
            dispatch_completed.fetch_add(1, Ordering::SeqCst);
            Ok(json!("done"))
        })?;
        for id in 0..DISPATCH_WORKERS {
            client.send(&json!([id, "archive", null]))?;
        }
        for _ in 0..DISPATCH_WORKERS {
            entered_rx.recv_timeout(Duration::from_secs(5))?;
        }
        client.send(&json!([100, "archive", null]))?; // queued behind the pool
        client.send(&json!([101, "stop", null]))?; // bypass thread
        entered_rx.recv_timeout(Duration::from_secs(5))?; // stop entered
        drop(client);
        assert!(
            done_rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "server exited while accepted dispatch was still blocked"
        );
        // Release the running calls; the queued call must then start and
        // the server must keep waiting for it too.
        for _ in 0..DISPATCH_WORKERS + 1 {
            release_tx.send(())?;
        }
        entered_rx.recv_timeout(Duration::from_secs(5))?; // queued call entered
        assert!(
            done_rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "server exited while the queued dispatch was still blocked"
        );
        release_tx.send(())?;
        let outcome = done_rx.recv_timeout(Duration::from_secs(5))?;
        assert!(
            outcome.is_err(),
            "disconnect must still surface as an error"
        );
        assert_eq!(
            completed.load(Ordering::SeqCst),
            DISPATCH_WORKERS + 2,
            "every accepted dispatch ran to completion"
        );
        Ok(())
    }

    #[test]
    fn drain_is_bounded_when_dispatch_never_returns() -> Result<()> {
        // The drain window is a bound, not a promise to wait forever: a
        // hung dispatch cannot hold the process past it.
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let (mut client, done_rx) = serve_in_background(Duration::from_millis(200), move |_| {
            let _ = entered_tx.send(());
            let _ = release_rx.lock().unwrap().recv();
            Ok(json!("done"))
        })?;
        client.send(&json!([0, "archive", null]))?;
        entered_rx.recv_timeout(Duration::from_secs(5))?;
        drop(client);
        let started = std::time::Instant::now();
        let outcome = done_rx.recv_timeout(Duration::from_secs(5))?;
        assert!(outcome.is_err());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "drain waited {:?} past its bound",
            started.elapsed()
        );
        release_tx.send(())?; // let the abandoned worker finish
        Ok(())
    }

    #[test]
    fn malformed_request_drains_in_flight_dispatch() -> Result<()> {
        // A framing/format failure ends the read loop the same way a
        // disconnect does; accepted dispatch still finishes first and
        // the format error is what surfaces.
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dispatch_completed = completed.clone();
        let (mut client, done_rx) = serve_in_background(Duration::from_secs(30), move |_| {
            let _ = entered_tx.send(());
            let _ = release_rx.lock().unwrap().recv();
            dispatch_completed.fetch_add(1, Ordering::SeqCst);
            Ok(json!("done"))
        })?;
        client.send(&json!([0, "archive", null]))?;
        entered_rx.recv_timeout(Duration::from_secs(5))?;
        client.send(&json!("not-a-request"))?;
        assert!(
            done_rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "server exited on the malformed frame while dispatch was blocked"
        );
        release_tx.send(())?;
        let outcome = done_rx.recv_timeout(Duration::from_secs(5))?;
        let error = outcome.unwrap_err();
        assert!(error.contains("格式无效"), "{error}");
        assert_eq!(completed.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[test]
    fn dead_workers_release_queued_dispatch_instead_of_wedging_drain() -> Result<()> {
        // If every worker panics, queued items must drop with the
        // receiver and release their in-flight counts; otherwise the
        // drain after a disconnect waits out the full bound on work
        // nobody will ever run.
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (mut client, done_rx) = serve_in_background(Duration::from_secs(30), move |_| {
            let _ = entered_tx.send(());
            panic!("dispatch panicked");
        })?;
        for id in 0..DISPATCH_WORKERS {
            client.send(&json!([id, "archive", null]))?;
        }
        for _ in 0..DISPATCH_WORKERS {
            entered_rx.recv_timeout(Duration::from_secs(5))?;
        }
        client.send(&json!([100, "archive", null]))?; // queued, never runs
        drop(client);
        let outcome = done_rx.recv_timeout(Duration::from_secs(5))?;
        assert!(outcome.is_err());
        Ok(())
    }

    #[test]
    fn oversize_reply_gets_an_error_frame_instead_of_silence() -> Result<()> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let mut client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let server = Channel::new(listener.accept()?.0, [7; 32])?;
        let (writer, _reader) = server.split()?;
        send_reply(&Mutex::new(writer), 9, Ok(json!("x".repeat(LIMIT + 1))));
        let reply = client.read()?;
        assert_eq!(reply["id"], 9);
        assert!(reply["error"].as_str().unwrap().contains("过大"), "{reply}");
        Ok(())
    }

    #[test]
    fn accepted_session_clears_the_handshake_timeouts() -> Result<()> {
        // Issue #182: only the read timeout was cleared after the
        // handshake, so a large reply whose write stalled past the
        // 8-second handshake budget failed mid-frame and took the
        // connection (and the WSL core) down with it.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let worker = std::thread::spawn(move || accept_client(listener, [7; 32]));
        let mut client = Channel::new(TcpStream::connect(address)?, [7; 32])?;
        assert_eq!(client.read()?, json!(["hello", VERSION, PROTOCOL]));
        client.send(&json!(["connect", VERSION, PROTOCOL]))?;
        let server = worker.join().unwrap()?;
        assert_eq!(server.stream.read_timeout()?, None);
        assert_eq!(server.stream.write_timeout()?, None);
        Ok(())
    }

    #[cfg(not(windows))]
    #[test]
    fn remote_session_clears_the_handshake_timeouts() -> Result<()> {
        // Client side of issue #182: entering the session through Remote
        // must clear the write timeout as well as the read timeout.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let _server = Channel::new(listener.accept()?.0, [7; 32])?;
        let remote = Remote::new(client)?;
        let writer = remote.inner.writer.lock().unwrap();
        let writer = writer.as_ref().unwrap();
        assert_eq!(writer.stream.read_timeout()?, None);
        assert_eq!(writer.stream.write_timeout()?, None);
        Ok(())
    }

    #[test]
    fn failed_reply_write_shuts_the_connection_down() -> Result<()> {
        // A reply write that fails mid-frame desyncs the stream and its
        // HMAC counters; send_reply must close the socket so the reader
        // loop ends and the client reconnects, instead of queueing more
        // replies onto the corrupt stream (issue #182).
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let _client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let server = Channel::new(listener.accept()?.0, [7; 32])?;
        let (writer, mut reader) = server.split()?;
        writer.stream.shutdown(Shutdown::Write)?;
        send_reply(&Mutex::new(writer), 9, Ok(json!("ok")));
        let started = std::time::Instant::now();
        assert!(reader.read().is_err());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "reader waited {:?} on a desynced stream",
            started.elapsed()
        );
        Ok(())
    }

    #[test]
    fn poisoned_writer_lock_shuts_the_connection_down() -> Result<()> {
        // Issue #313: send_reply used `if let Ok(writer) = lock()`, so a
        // lock poisoned by a panic mid-send silently dropped this and
        // every later reply while the connection stayed open, leaving
        // pending calls to hang until their budgets expired. It must
        // instead mark the writer broken and shut the socket down so
        // the reader loop ends and the client reconnects.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let _client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let server = Channel::new(listener.accept()?.0, [7; 32])?;
        let (writer, mut reader) = server.split()?;
        let writer = Arc::new(Mutex::new(writer));
        let poisoner = writer.clone();
        let panicked = std::thread::spawn(move || {
            let _guard = poisoner.lock().unwrap();
            panic!("panic while holding the writer lock");
        })
        .join();
        assert!(panicked.is_err());
        send_reply(&writer, 9, Ok(json!("ok")));
        let started = std::time::Instant::now();
        assert!(reader.read().is_err());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "reader waited {:?} on a desynced stream",
            started.elapsed()
        );
        // A later reply on the still-poisoned lock must stay a no-op
        // (no panic, no frame spliced onto the broken stream).
        send_reply(&writer, 10, Ok(json!("ok")));
        Ok(())
    }

    #[test]
    fn failed_reply_write_marks_writer_broken_and_never_reuses_stream() -> Result<()> {
        // Issue #313: after a non-oversize write failure the writer is
        // marked broken, so later replies are dropped instead of being
        // spliced onto a possibly partial frame — even if shutting the
        // socket down had failed.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let _client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let server = Channel::new(listener.accept()?.0, [7; 32])?;
        let (writer, _reader) = server.split()?;
        writer.stream.shutdown(Shutdown::Write)?;
        let writer = Mutex::new(writer);
        send_reply(&writer, 9, Ok(json!("ok")));
        {
            let guard = writer.lock().unwrap();
            assert!(guard.broken);
            assert_eq!(guard.counter, 0);
        }
        send_reply(&writer, 10, Ok(json!("ok")));
        let guard = writer.lock().unwrap();
        assert!(guard.broken);
        assert_eq!(guard.counter, 0);
        Ok(())
    }

    #[test]
    fn oversize_error_frame_write_failure_shuts_the_connection_down() -> Result<()> {
        // The small error frame answering an oversize reply can itself
        // fail mid-write; that must break the stream exactly like any
        // other reply write failure (issue #313).
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let _client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let server = Channel::new(listener.accept()?.0, [7; 32])?;
        let (writer, mut reader) = server.split()?;
        writer.stream.shutdown(Shutdown::Write)?;
        let writer = Mutex::new(writer);
        send_reply(&writer, 9, Ok(json!("x".repeat(LIMIT + 1))));
        assert!(writer.lock().unwrap().broken);
        let started = std::time::Instant::now();
        assert!(reader.read().is_err());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "reader waited {:?} on a desynced stream",
            started.elapsed()
        );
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
        sender.send_counter = 0;
        sender.send(&json!("hello"))?;
        assert_eq!(receiver.read()?, "hello");
        sender.send_counter = 0;
        sender.send(&json!("hello"))?;
        assert!(receiver.read().is_err());
        Ok(())
    }
}
