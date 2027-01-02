use crate::{Core, VERSION};
use anyhow::{bail, ensure, Context, Result};
use hmac::{Hmac, KeyInit, Mac};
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
/// allowance + 210s execution, issue #312; the budget runs from
/// the completed write, issue #508, so accepted dispatch has at
/// most that long left when a client disconnects) plus margin, so
/// any single operation that would have completed inside its budget
/// is not killed
/// mid-write by one call's timeout disconnecting the socket; a hung
/// dispatch still cannot hold the process forever.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(270);
/// Session write stall bound (issue #394). The 8-second handshake write
/// timeout killed large replies mid-frame (issue #182), so it must not
/// leak into the session; but clearing it entirely left the send phase
/// with no deadline at all. This bound is per blocking send, not per
/// frame: a large frame that keeps making progress is never cut off,
/// only a peer that accepts no bytes for this long — far beyond any
/// legitimate loopback/WSL write stall — fails the write, and the
/// failure is then treated as desync (broken writer, socket shutdown).
/// The primary bound remains the client's per-call deadline, which
/// covers sending and waiting for the reply once the writer picks a
/// frame up and disconnects the endpoint on expiry (waiting in the
/// write queue is bounded separately, see `WRITE_QUEUE_TIMEOUT`);
/// this stall bound additionally lets the server recover from a peer
/// that stops reading and never disconnects.
const SESSION_WRITE_TIMEOUT: Duration = Duration::from_secs(120);
/// Queued request frames waiting for the client's writer thread. A full
/// queue means the writer is stalled on a peer that stopped reading, so
/// the call fails and the endpoint disconnects instead of queueing
/// unbounded frames behind a dead send (issue #394).
const REQUEST_QUEUE: usize = 256;
/// How long a request frame may wait in the client's write queue
/// before the writer picks it up (issue #508). This wait is bounded
/// separately and does not eat the call's execution budget: the
/// budget (server dispatch-queue allowance plus execution, issue
/// #312) only starts once the frame is actually written, so write
/// queueing and server queueing cannot double-charge one call and
/// kill it mid-execution. A frame that expires here provably never
/// reached the wire, so the call fails as unsent and safely
/// retryable without disconnecting the endpoint. The bound matches
/// the server dispatch-queue allowance; a writer that cannot drain
/// even bypass frames (which jump the queue) in this long is stalled
/// on the frame it is writing, whose own budget disconnects the
/// endpoint when it expires.
const WRITE_QUEUE_TIMEOUT: Duration = Duration::from_secs(30);
/// Queued replies waiting for the server's writer thread. Overflow
/// shuts the connection down: dropping replies silently would leave
/// callers hanging until their budgets expire (issue #394).
const REPLY_QUEUE: usize = 256;
/// How long serve waits for queued replies to flush after accepted
/// dispatch has drained, before shutting the socket down anyway.
const REPLY_FLUSH_TIMEOUT: Duration = Duration::from_secs(5);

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

/// Replace the handshake timeouts once the authenticated session
/// starts. The read side is cleared (replies may legitimately take the
/// whole per-call budget), and the 8-second handshake write timeout —
/// which killed large replies mid-frame when it leaked into the
/// session (issue #182) — is replaced by the far larger session write
/// stall bound instead of being cleared outright (issue #394): a
/// progressing large write is never cut off, a peer that stops
/// reading eventually fails the write and the stream is treated as
/// desynced. Session liveness is primarily bounded by the client's
/// per-call deadline covering sending and waiting for the reply once
/// the writer picks a frame up (write-queue waiting is bounded
/// separately, issue #508); on expiry it disconnects explicitly, and
/// that shutdown unblocks any writer still parked in a stalled write.
fn enter_session(stream: &TcpStream) -> Result<()> {
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(Some(SESSION_WRITE_TIMEOUT))?;
    Ok(())
}

struct ChannelWriter {
    stream: TcpStream,
    key: [u8; 32],
    counter: u64,
    /// Set once a write may have left a partial frame on the wire:
    /// the stream and its HMAC counter can no longer be trusted, so
    /// no further frame may ever be spliced onto it, even if shutting
    /// the socket down failed (issue #313).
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

/// Events one in-flight call waits on. The queue and the reply
/// reader report through the same channel so the caller can tell a
/// frame that provably never reached the wire (`Unsent`, safely
/// retryable) from one that was picked up for writing (`PickedUp`,
/// after which a timeout means the result is unknown) and from the
/// reply itself (issue #508).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
enum CallEvent {
    /// The writer thread took the frame out of the queue at this
    /// instant and is about to write it; the write itself is bounded
    /// from here. Sent under the queue lock as the frame leaves the
    /// queue, so a caller whose queue wait expires concurrently can
    /// rely on this event already being in its channel whenever the
    /// frame is no longer queued.
    PickedUp(std::time::Instant),
    /// The frame was fully written at this instant; the call's
    /// budget (server dispatch-queue allowance plus execution) runs
    /// from here, aligned with when the server can start queueing
    /// it, so neither write queueing nor the write itself eats the
    /// budget.
    Sent(std::time::Instant),
    /// The frame expired in the write queue and was dropped without
    /// ever being written.
    Unsent,
    /// The reply frame, or a disconnect failure message.
    Reply(std::result::Result<Value, String>),
}

type PendingReply = mpsc::Sender<CallEvent>;

/// One request frame waiting for the client's writer thread, with
/// the deadline for its write-queue wait (`WRITE_QUEUE_TIMEOUT`).
/// A frame still queued at that deadline is dropped unsent and the
/// caller is told so explicitly; it is never sent late, which would
/// be a resend in disguise.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
struct QueuedRequest {
    id: u64,
    frame: Value,
    queue_deadline: std::time::Instant,
    /// Bypass methods (stop/decide/decide_builtin_chat/revision, the
    /// same set that bypasses the server dispatch pool) jump ahead
    /// of unsent ordinary frames, so cancelling or approving never
    /// waits behind ordinary backlog on the client either (#508).
    priority: bool,
    events: PendingReply,
}

enum EnqueueRequestError {
    /// Writer stalled behind a peer that stopped reading.
    Full,
    /// Endpoint already disconnected.
    Closed,
}

/// Outcome of a caller claiming its frame back after the write-queue
/// wait expired; the queue lock arbitrates against the writer.
enum ExpireOutcome {
    /// The frame was still queued and has been removed: it provably
    /// never reached the wire.
    Unsent,
    /// The frame is no longer in a lane. That alone does not prove
    /// it never reached the wire: the writer may have picked it up
    /// and be writing it right now, the writer may have dropped it
    /// as expired, or `close` may have cleared it unsent while the
    /// endpoint disconnects. The caller must drain its event
    /// channel to learn which: pickup and expiry events are queued
    /// under the lock before the frame can be observed as gone, a
    /// frame cleared by `close` gets disconnect's unsent `Reply`,
    /// and a picked-up frame gets `PickedUp` followed by
    /// disconnect's unknown-result `Reply`.
    NotQueued,
}

/// Bounded queue feeding the client's single writer thread. Calls
/// only enqueue here and then wait on their event channel, so no
/// call ever blocks on the writer lock or inside a stalled send
/// (issue #394). Two FIFO lanes: bypass frames are taken before
/// unsent ordinary frames, FIFO within each lane (issue #508).
/// Ordinary frames cannot be starved without bound by a stream of
/// bypass frames: their write-queue wait is capped and expiry is an
/// explicit unsent error, and bypass frames are tiny, so a working
/// writer drains them between ordinary frames.
struct RequestQueue {
    state: Mutex<RequestQueueState>,
    changed: Condvar,
}

struct RequestQueueState {
    priority: VecDeque<QueuedRequest>,
    ordinary: VecDeque<QueuedRequest>,
    /// A frame is being written by the writer thread.
    writing: bool,
    closed: bool,
}

impl RequestQueueState {
    /// Both lanes, bypass first. A method so the two field borrows
    /// are disjoint; through the mutex guard they would not be.
    fn lanes_mut(&mut self) -> [&mut VecDeque<QueuedRequest>; 2] {
        [&mut self.priority, &mut self.ordinary]
    }
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
impl RequestQueue {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(RequestQueueState {
                priority: VecDeque::new(),
                ordinary: VecDeque::new(),
                writing: false,
                closed: false,
            }),
            changed: Condvar::new(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RequestQueueState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn enqueue(&self, entry: QueuedRequest) -> std::result::Result<(), EnqueueRequestError> {
        let mut state = self.lock();
        if state.closed {
            return Err(EnqueueRequestError::Closed);
        }
        if state.priority.len() + state.ordinary.len() >= REQUEST_QUEUE {
            return Err(EnqueueRequestError::Full);
        }
        if entry.priority {
            state.priority.push_back(entry);
        } else {
            state.ordinary.push_back(entry);
        }
        self.changed.notify_all();
        Ok(())
    }

    /// Close the queue and return the ids of the frames cleared
    /// unsent, so disconnect can tell those callers their operation
    /// never executed instead of reporting an unknown result.
    fn close(&self) -> Vec<u64> {
        let mut state = self.lock();
        state.closed = true;
        let mut unsent = Vec::new();
        for lane in state.lanes_mut() {
            unsent.extend(lane.drain(..).map(|entry| entry.id));
        }
        self.changed.notify_all();
        unsent
    }

    /// Claim a frame back after its write-queue wait expired. Only
    /// a frame still in a lane can be claimed unsent. A frame gone
    /// from the lanes is never reported unsent from here, not even
    /// when the queue is closed: it may have been cleared by
    /// `close`, but it may equally have been picked up by the
    /// writer just before the close and already be partly on the
    /// wire, and calling that safely retryable would invite a
    /// duplicate execution. The caller's event channel tells the
    /// two apart (see `ExpireOutcome::NotQueued`).
    fn expire(&self, id: u64) -> ExpireOutcome {
        let mut state = self.lock();
        for lane in state.lanes_mut() {
            if let Some(index) = lane.iter().position(|entry| entry.id == id) {
                lane.remove(index);
                return ExpireOutcome::Unsent;
            }
        }
        ExpireOutcome::NotQueued
    }

    /// Next frame for the writer thread; `None` once closed.
    /// Expired frames in both lanes are dropped unsent and their
    /// callers notified, then the oldest bypass frame wins over
    /// unsent ordinary frames. Only the writer thread spawned for a
    /// live Remote calls this, which is Windows/test-only; other
    /// builds still compile the queue.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    fn next(&self) -> Option<QueuedRequest> {
        let mut state = self.lock();
        loop {
            if state.closed {
                return None;
            }
            let now = std::time::Instant::now();
            for lane in state.lanes_mut() {
                let mut index = 0;
                while index < lane.len() {
                    if lane[index].queue_deadline <= now {
                        let expired = lane.remove(index).expect("index checked");
                        // Unbounded channel: never blocks under the lock.
                        let _ = expired.events.send(CallEvent::Unsent);
                    } else {
                        index += 1;
                    }
                }
            }
            let entry = state
                .priority
                .pop_front()
                .or_else(|| state.ordinary.pop_front());
            if let Some(entry) = entry {
                state.writing = true;
                // Report pickup under the lock, before the frame can
                // be observed as gone from the queue (see CallEvent).
                let _ = entry.events.send(CallEvent::PickedUp(now));
                return Some(entry);
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(|error| error.into_inner());
        }
    }

    fn write_finished(&self) {
        self.lock().writing = false;
    }
}

struct RemoteInner {
    requests: Arc<RequestQueue>,
    /// Lock-free clone of the session socket. The writer thread may be
    /// parked in a stalled send, so disconnect must be able to shut
    /// the socket down — unblocking that send — without depending on
    /// the writer making progress first.
    socket: TcpStream,
    pending: Mutex<HashMap<u64, PendingReply>>,
    next_id: AtomicU64,
    disconnected: AtomicBool,
}

impl RemoteInner {
    /// Mark the endpoint disconnected, close the socket and fail every
    /// in-flight call. Nothing is resent: an operation that reached
    /// the wire may or may not have executed, so its caller must
    /// reconnect and confirm state. A frame still in the write queue
    /// provably never executed and is reported as unsent instead
    /// (issue #508).
    fn disconnect(&self) {
        if self.disconnected.swap(true, Ordering::SeqCst) {
            return;
        }
        // Shut the socket down first: this is what unblocks a send
        // stalled on a peer that stopped reading. Even if the shutdown
        // does not unblock it (unverified on Windows), no caller is
        // parked in that send any more — calls wait on their event
        // channel with the remaining budget and return by deadline.
        let _ = self.socket.shutdown(Shutdown::Both);
        let unsent = self.requests.close();
        if let Ok(mut pending) = self.pending.lock() {
            for (id, sender) in pending.drain() {
                let message = if unsent.contains(&id) {
                    "WSL 连接中断，操作未发送、未执行，请重新连接后重试"
                } else {
                    "WSL 连接中断，操作结果未知，请重新连接"
                };
                let _ = sender.send(CallEvent::Reply(Err(message.to_string())));
            }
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
        self.call_with_budgets(
            method,
            args,
            execution_timeout,
            DISPATCH_QUEUE_TIMEOUT,
            WRITE_QUEUE_TIMEOUT,
        )
    }

    fn call_with_budgets<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        args: Value,
        execution_timeout: Duration,
        dispatch_queue_timeout: Duration,
        write_queue_timeout: Duration,
    ) -> Result<T> {
        // Ordinary calls may spend up to the dispatch queue allowance
        // waiting for a worker before their execution budget starts
        // (issue #312); bypass calls never queue on the server, so
        // they get no allowance.
        let timeout = client_budget(method, execution_timeout, dispatch_queue_timeout);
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
            .insert(id, sender.clone());
        if inner.disconnected.load(Ordering::SeqCst) {
            if let Ok(mut pending) = inner.pending.lock() {
                pending.remove(&id);
            }
            bail!("WSL 已断开，请重新连接");
        }
        // Hand the frame to the writer thread instead of sending under
        // a lock here: this call then waits only on its event channel,
        // even if the writer is parked in a stalled send or this
        // frame queues behind one (issue #394). The wait has three
        // separately bounded phases (issue #508): queueing for the
        // writer, capped by the write-queue timeout and failing as
        // unsent/retryable without disconnecting; the write itself,
        // bounded by the call budget from pickup so a stalled send
        // still disconnects as unknown (issue #394); then waiting
        // for the reply within the call budget from the completed
        // write, so neither write queueing nor the write can eat
        // the server queue allowance or the execution budget.
        let queue_deadline = std::time::Instant::now() + write_queue_timeout;
        if let Err(error) = inner.requests.enqueue(QueuedRequest {
            id,
            frame: json!([id, method, args]),
            queue_deadline,
            priority: bypasses_dispatch_pool(method),
            events: sender,
        }) {
            if let Ok(mut pending) = inner.pending.lock() {
                pending.remove(&id);
            }
            inner.disconnect();
            match error {
                EnqueueRequestError::Full => bail!(
                    "WSL 发送队列已满，对端可能已停止读取，连接已断开、操作未发送，请重新连接后确认状态"
                ),
                EnqueueRequestError::Closed => bail!("WSL 已断开，请重新连接"),
            }
        }
        // `awaiting_event` covers the race where the queue wait
        // expired just as the writer took or dropped the frame, or
        // disconnect closed the queue: the matching event is
        // already in the channel or on its way from disconnect
        // (see ExpireOutcome::NotQueued), so this wait is short
        // and only guards against hanging.
        enum Phase {
            Queued,
            Writing(std::time::Instant),
            WaitingReply(std::time::Instant),
        }
        let mut phase = Phase::Queued;
        let mut awaiting_event = false;
        let reply = loop {
            let wait_deadline = if awaiting_event {
                std::time::Instant::now() + Duration::from_secs(5)
            } else {
                match phase {
                    Phase::Queued => queue_deadline,
                    Phase::Writing(deadline) | Phase::WaitingReply(deadline) => deadline,
                }
            };
            match receiver
                .recv_timeout(wait_deadline.saturating_duration_since(std::time::Instant::now()))
            {
                Ok(CallEvent::PickedUp(picked_up)) => {
                    phase = Phase::Writing(picked_up + timeout);
                    awaiting_event = false;
                }
                Ok(CallEvent::Sent(sent)) => {
                    phase = Phase::WaitingReply(sent + timeout);
                    awaiting_event = false;
                }
                Ok(CallEvent::Unsent) => {
                    if let Ok(mut pending) = inner.pending.lock() {
                        pending.remove(&id);
                    }
                    bail!("WSL 操作 {method} 在发送队列等待超时，操作未发送、未执行，可安全重试");
                }
                Ok(CallEvent::Reply(Ok(reply))) => break reply,
                Ok(CallEvent::Reply(Err(message))) => bail!("{message}"),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if awaiting_event {
                        // The queue said the frame left it but no event
                        // arrived: treat it as possibly on the wire.
                        if let Ok(mut pending) = inner.pending.lock() {
                            pending.remove(&id);
                        }
                        inner.disconnect();
                        bail!("WSL 连接中断，操作结果未知，请重新连接");
                    }
                    match phase {
                        Phase::Queued => match inner.requests.expire(id) {
                            ExpireOutcome::Unsent => {
                                if let Ok(mut pending) = inner.pending.lock() {
                                    pending.remove(&id);
                                }
                                // Provably never sent: no disconnect,
                                // other in-flight calls are unaffected.
                                bail!(
                                    "WSL 操作 {method} 在发送队列等待超时，操作未发送、未执行，可安全重试"
                                );
                            }
                            // Gone from the lanes, possibly picked
                            // up and already writing while a
                            // disconnect closed the queue: drain
                            // the channel instead of guessing
                            // unsent. PickedUp leads to the
                            // unknown-result Reply, a frame
                            // cleared by close to the unsent one.
                            ExpireOutcome::NotQueued => awaiting_event = true,
                        },
                        Phase::Writing(_) | Phase::WaitingReply(_) => {
                            if let Ok(mut pending) = inner.pending.lock() {
                                pending.remove(&id);
                            }
                            // The frame was picked up for writing and
                            // either the write stalled or no reply
                            // arrived within the budget (dispatch
                            // queue allowance plus execution for
                            // pooled calls): the core is stuck or
                            // desynced, or the send itself stalled.
                            // Keep the established semantics:
                            // disconnect explicitly and never resend.
                            // A merely saturated pool no longer lands
                            // here: queued calls are answered
                            // busy-unexecuted at the queue deadline
                            // instead (issue #312).
                            inner.disconnect();
                            bail!(
                                "WSL 操作 {method} 超过 {} 秒未完成（发送或等待回复），连接已断开、操作结果未知，请重新连接后确认状态，不要直接重发",
                                timeout.as_secs()
                            );
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("WSL 连接中断，操作结果未知，请重新连接")
                }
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
    // The cloned halves share one socket, so this replaces the
    // handshake timeouts for both directions (issues #182, #394).
    enter_session(&writer.stream)?;
    let socket = writer.stream.try_clone()?;
    let inner = Arc::new(RemoteInner {
        requests: RequestQueue::new(),
        socket,
        pending: Mutex::new(HashMap::new()),
        next_id: AtomicU64::new(0),
        disconnected: AtomicBool::new(false),
    });
    // Own the write half: the only thread that sends request frames,
    // so the HMAC counter needs no lock and a stalled send parks only
    // this thread, never a caller (issue #394). A send failure may
    // have left a partial frame on the wire, so it disconnects the
    // endpoint instead of splicing further frames onto the stream.
    {
        let worker = inner.clone();
        std::thread::spawn(move || {
            struct DisconnectOnPanic(Arc<RemoteInner>);
            impl Drop for DisconnectOnPanic {
                fn drop(&mut self) {
                    if std::thread::panicking() {
                        self.0.disconnect();
                    }
                }
            }
            let _guard = DisconnectOnPanic(worker.clone());
            let mut writer = writer;
            while let Some(entry) = worker.requests.next() {
                if worker.disconnected.load(Ordering::SeqCst) {
                    break;
                }
                let sent = writer.send(&entry.frame);
                if sent.is_ok() {
                    // Anchor the caller's budget at the completed
                    // write (issue #508).
                    let _ = entry
                        .events
                        .send(CallEvent::Sent(std::time::Instant::now()));
                }
                worker.requests.write_finished();
                if sent.is_err() {
                    worker.disconnect();
                    break;
                }
            }
        });
    }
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
                    let _ = sender.send(CallEvent::Reply(Ok(reply)));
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

/// Write one reply frame. Only the reply writer thread calls this, so
/// the writer and its HMAC counter need no lock — the lock poisoning
/// of issue #313 cannot occur — and a stalled write parks only that
/// thread, never the read loop or a dispatch worker (issue #394).
fn write_reply(writer: &mut ChannelWriter, id: u64, result: Result<Value>) {
    let response = match result {
        Ok(result) => json!({"id": id, "result": result}),
        Err(error) => json!({"id": id, "error": format!("{error:#}")}),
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
            if let Err(error) =
                writer.send(&json!({"id": id, "error": "核心消息过大：请缩小读取范围后重试"}))
            {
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

/// Bounded FIFO feeding the server's single reply writer thread.
/// Enqueueing never blocks on the socket, so the read loop can always
/// keep reading stop/decide even while a reply write is stalled on a
/// client that stopped reading, and dispatch workers are freed as
/// soon as their reply is queued (issue #394). Previously every
/// `send_reply` waited on the writer lock inline — the read loop
/// included, when answering a queue-full busy error — so one stalled
/// write stopped the server reading requests at all.
struct ReplySender {
    state: Mutex<ReplyQueueState>,
    changed: Condvar,
    /// Lock-free clone of the session socket, for shutting the
    /// connection down on queue overflow or a stuck flush without
    /// waiting for the writer thread.
    socket: TcpStream,
}

struct ReplyQueueState {
    pending: VecDeque<(u64, Result<Value>)>,
    /// A write is in progress on the writer thread.
    writing: bool,
    /// Serve is ending: no new replies, writer exits once drained.
    closed: bool,
    /// Stream desynced or queue overflowed: drop everything queued
    /// and shut the socket down so the client reconnects instead of
    /// hanging on replies that will never arrive.
    broken: bool,
}

impl ReplySender {
    fn new(socket: TcpStream) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ReplyQueueState {
                pending: VecDeque::new(),
                writing: false,
                closed: false,
                broken: false,
            }),
            changed: Condvar::new(),
            socket,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ReplyQueueState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Queue one reply for the writer thread. Never blocks on the
    /// socket; on overflow the connection is shut down explicitly
    /// rather than dropping the reply silently.
    fn send_reply(&self, id: u64, result: Result<Value>) {
        let overflow = {
            let mut state = self.lock();
            if state.closed || state.broken {
                return;
            }
            if state.pending.len() >= REPLY_QUEUE {
                state.broken = true;
                state.pending.clear();
                true
            } else {
                state.pending.push_back((id, result));
                false
            }
        };
        self.changed.notify_all();
        if overflow {
            eprintln!(
                "WSL 回复队列已满（id {id}），对端可能已停止读取，连接已断开、未完成操作结果未知，请重新连接后确认状态"
            );
            let _ = self.socket.shutdown(Shutdown::Both);
        }
    }

    /// Mark the stream broken from the writer thread (write failure
    /// already shut the socket down in `write_reply`, or the writer
    /// thread panicked): queued replies are dropped, never spliced
    /// onto a possibly partial frame.
    fn mark_broken(&self) {
        let mut state = self.lock();
        state.broken = true;
        state.pending.clear();
        drop(state);
        self.changed.notify_all();
    }

    /// Next reply for the writer thread; `None` once closed and
    /// drained, or broken.
    fn next(&self) -> Option<(u64, Result<Value>)> {
        let mut state = self.lock();
        loop {
            if state.broken {
                state.pending.clear();
                return None;
            }
            if let Some(entry) = state.pending.pop_front() {
                state.writing = true;
                return Some(entry);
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

    fn write_finished(&self) {
        self.lock().writing = false;
        self.changed.notify_all();
    }

    /// Stop accepting replies and wait, bounded, for the queue to
    /// flush. Accepted dispatch has already drained by the time serve
    /// calls this, but its replies may still be queued here; exiting
    /// without flushing would lose them. A writer still stalled at
    /// the bound is shut down instead of holding the process.
    fn close_and_flush(&self, timeout: Duration) {
        let deadline = std::time::Instant::now() + timeout;
        let mut state = self.lock();
        state.closed = true;
        self.changed.notify_all();
        while !state.broken && (!state.pending.is_empty() || state.writing) {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                drop(state);
                eprintln!("WSL 回复在 {timeout:?} 内未写完，连接已断开，未完成操作结果未知");
                let _ = self.socket.shutdown(Shutdown::Both);
                self.mark_broken();
                return;
            }
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(|error| error.into_inner())
                .0;
        }
    }
}

/// Spawn the reply writer thread owning the write half. If it ever
/// panics mid-write, the guard marks the stream broken and shuts the
/// socket down — the same fail-closed outcome the poisoned-lock path
/// had (issue #313), now without a lock to poison.
fn spawn_reply_writer(writer: ChannelWriter) -> Result<Arc<ReplySender>> {
    let sender = ReplySender::new(writer.stream.try_clone()?);
    let queue = sender.clone();
    std::thread::spawn(move || {
        struct BrokenOnPanic(Arc<ReplySender>);
        impl Drop for BrokenOnPanic {
            fn drop(&mut self) {
                if std::thread::panicking() {
                    eprintln!(
                        "WSL 回复写入线程异常，连接已断开、未完成操作结果未知，请重新连接后确认状态"
                    );
                    let _ = self.0.socket.shutdown(Shutdown::Both);
                    self.0.mark_broken();
                }
            }
        }
        let _guard = BrokenOnPanic(queue.clone());
        let mut writer = writer;
        while let Some((id, result)) = queue.next() {
            write_reply(&mut writer, id, result);
            let broken = writer.broken;
            queue.write_finished();
            if broken {
                queue.mark_broken();
                break;
            }
        }
    });
    Ok(sender)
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
    fn run_reaper(&self, writer: &ReplySender) {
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
                writer.send_reply(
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
    fn worker_exited(&self, writer: &ReplySender) {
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
            writer.send_reply(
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
    writer: Arc<ReplySender>,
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
    // The cloned halves share one socket, so this replaces the
    // handshake timeouts for both directions (issues #182, #394).
    enter_session(&writer.stream)?;
    // Replies go through a dedicated writer thread: enqueueing never
    // blocks on a stalled write, so the read loop below always keeps
    // reading stop/decide (issue #394).
    let writer = spawn_reply_writer(writer)?;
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
                    writer.send_reply(
                        entry.id,
                        Err(anyhow::anyhow!(
                            "WSL 核心繁忙，操作排队超时未执行，请稍后重试"
                        )),
                    );
                } else {
                    let result = dispatch(entry.request);
                    writer.send_reply(entry.id, result);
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
                writer.send_reply(id, result);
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
                    writer.send_reply(entry.id, Err(anyhow::anyhow!("WSL 核心繁忙，请稍后重试")));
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
    // Replies from drained dispatch may still be queued on the writer
    // thread; flush them (bounded) before returning and exiting.
    writer.close_and_flush(REPLY_FLUSH_TIMEOUT);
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

    #[test]
    fn oversized_reply_is_recoverable_and_keeps_the_channel_open() -> Result<()> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let worker = std::thread::spawn(move || accept_client(listener, [7; 32]));
        let mut client = Channel::new(TcpStream::connect(address)?, [7; 32])?;
        assert_eq!(client.read()?, json!(["hello", VERSION, PROTOCOL]));
        client.send(&json!(["connect", VERSION, PROTOCOL]))?;
        let mut server = worker.join().unwrap()?;
        server.send(&json!("connected"))?;
        assert_eq!(client.read()?, "connected");

        let (mut writer, mut reader) = server.split()?;
        let oversized = "x".repeat(LIMIT + 1);
        write_reply(&mut writer, 1, Ok(json!(oversized)));
        let response = client.read()?;
        assert_eq!(response["id"], 1);
        assert_eq!(response["error"], "核心消息过大：请缩小读取范围后重试");

        write_reply(&mut writer, 2, Ok(json!({"ok": true})));
        let response = client.read()?;
        assert_eq!(response["id"], 2);
        assert_eq!(response["result"], json!({"ok": true}));

        // Round-trip a normal request through the reader side too.
        client.send(&json!([3, "revision", []]))?;
        let request = reader.read()?;
        assert_eq!(request, json!([3, "revision", []]));
        write_reply(&mut writer, 3, Ok(json!(0)));
        assert_eq!(client.read()?, json!({"id": 3, "result": 0}));
        Ok(())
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
        // Issue #508 keeps this semantics for a frame that was sent:
        // only a frame that expired unsent in the write queue may
        // fail as retryable without disconnecting.
        let remote = remote_with_delayed_reply(Duration::from_millis(500))?;
        // Zero dispatch queue allowance: this exercises the execution
        // budget alone, without waiting out the production deadline.
        let error = remote
            .call_with_budgets::<String>(
                "probe_engine",
                Value::Null,
                Duration::from_millis(50),
                Duration::ZERO,
                Duration::from_secs(5),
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
    fn disconnect_is_prompt_while_the_writer_is_stalled_on_a_peer_that_stopped_reading(
    ) -> Result<()> {
        // The peer accepts but never reads, so a near-limit frame fills
        // the socket buffers and parks the writer thread inside send
        // (issue #182). disconnect must still return promptly, the
        // stalled call must fail instead of hanging the endpoint, and
        // later calls must fail fast instead of queueing behind the
        // stalled send.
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
        // Wait until the writer thread is actually writing the frame;
        // if it never is, fail loudly instead of passing vacuously.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if remote.inner.requests.lock().writing {
                break;
            }
            ensure!(
                std::time::Instant::now() < deadline,
                "writer never picked up the stalled frame"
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
        let error = remote
            .call_with_timeout::<String>("revision", Value::Null, Duration::from_secs(5))
            .unwrap_err();
        assert!(format!("{error:#}").contains("已断开"), "{error:#}");
        Ok(())
    }

    #[cfg(not(windows))]
    #[test]
    fn stalled_send_hits_the_call_deadline_and_disconnects() -> Result<()> {
        // Issue #394: the per-call budget used to start only after the
        // frame was written, so a send stalled on a peer that stopped
        // reading never triggered it and the call hung forever. The
        // write is bounded from pickup (issue #508), so a frame
        // stuck mid-write — possibly partly on the wire — still
        // fails explicitly as unknown and disconnects, unlike a
        // frame that expired unsent.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let _peer = listener.accept()?.0;
        let remote = Remote::new(client)?;
        let started = std::time::Instant::now();
        let error = remote
            .call_with_budgets::<String>(
                "events",
                json!("x".repeat(30 * 1024 * 1024)),
                Duration::from_millis(300),
                Duration::ZERO,
                Duration::from_secs(5),
            )
            .unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "stalled send returned after {:?}",
            started.elapsed()
        );
        let message = format!("{error:#}");
        assert!(message.contains("连接已断开"), "{message}");
        assert!(message.contains("不要直接重发"), "{message}");
        assert!(Endpoint::Wsl(remote).disconnected());
        Ok(())
    }

    #[cfg(not(windows))]
    #[test]
    fn call_queued_behind_a_stalled_send_expires_unsent_without_disconnecting() -> Result<()> {
        // Issues #394/#508: a stop queued behind a stalled writer
        // used to wait out its whole budget and then disconnect the
        // endpoint reporting an unknown result, even though its
        // frame provably never reached the wire. Its write-queue
        // wait is now bounded separately and expiry fails as unsent
        // and safely retryable, leaving the endpoint — and the
        // stalled call's own budget — untouched.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let _peer = listener.accept()?.0;
        let remote = Arc::new(Remote::new(client)?);
        let stalled_remote = remote.clone();
        let stalled = std::thread::spawn(move || {
            stalled_remote.call_with_budgets::<String>(
                "events",
                json!("x".repeat(30 * 1024 * 1024)),
                Duration::from_secs(30),
                Duration::ZERO,
                Duration::from_secs(5),
            )
        });
        // Wait until the writer is actually writing the large frame
        // before queueing stop behind it.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if remote.inner.requests.lock().writing {
                break;
            }
            ensure!(
                std::time::Instant::now() < deadline,
                "writer never picked up the stalled frame"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let started = std::time::Instant::now();
        let error = remote
            .call_with_budgets::<String>(
                "stop",
                Value::Null,
                Duration::from_secs(30),
                Duration::ZERO,
                Duration::from_millis(300),
            )
            .unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "queued call returned after {:?}",
            started.elapsed()
        );
        let message = format!("{error:#}");
        assert!(message.contains("未发送"), "{message}");
        assert!(message.contains("可安全重试"), "{message}");
        assert!(!message.contains("结果未知"), "{message}");
        assert!(!remote.inner.disconnected.load(Ordering::SeqCst));
        // Clean up: disconnecting now fails the stalled call as
        // unknown, since its frame may be partly on the wire.
        remote.inner.disconnect();
        let error = stalled.join().unwrap().unwrap_err();
        assert!(format!("{error:#}").contains("连接中断"), "{error:#}");
        Ok(())
    }

    #[cfg(not(windows))]
    #[test]
    fn disconnect_reports_queued_frame_unsent_and_writing_frame_unknown() -> Result<()> {
        // Issue #508: when disconnect lands with one frame being
        // written and another still queued behind it, the queued
        // caller must hear unsent/unexecuted (safe to retry after
        // reconnecting) while the writing caller — whose frame may
        // already be partly on the wire — must hear unknown, never
        // unsent.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let _peer = listener.accept()?.0;
        let remote = Arc::new(Remote::new(client)?);
        let writing_remote = remote.clone();
        let writing = std::thread::spawn(move || {
            writing_remote.call_with_budgets::<String>(
                "events",
                json!("x".repeat(30 * 1024 * 1024)),
                Duration::from_secs(30),
                Duration::ZERO,
                Duration::from_secs(5),
            )
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if remote.inner.requests.lock().writing {
                break;
            }
            ensure!(
                std::time::Instant::now() < deadline,
                "writer never picked up the stalled frame"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let queued_remote = remote.clone();
        let queued = std::thread::spawn(move || {
            queued_remote.call_with_budgets::<String>(
                "tasks",
                Value::Null,
                Duration::from_secs(30),
                Duration::ZERO,
                Duration::from_secs(30),
            )
        });
        loop {
            if remote.inner.requests.lock().ordinary.len() == 1 {
                break;
            }
            ensure!(
                std::time::Instant::now() < deadline,
                "second frame never queued behind the stalled write"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        remote.inner.disconnect();
        let message = format!("{:#}", queued.join().unwrap().unwrap_err());
        assert!(message.contains("未发送、未执行"), "{message}");
        assert!(!message.contains("结果未知"), "{message}");
        let message = format!("{:#}", writing.join().unwrap().unwrap_err());
        assert!(message.contains("结果未知"), "{message}");
        assert!(!message.contains("未发送"), "{message}");
        Ok(())
    }

    fn queued_request(
        id: u64,
        frame: Value,
        queue_deadline: std::time::Instant,
        priority: bool,
    ) -> (QueuedRequest, mpsc::Receiver<CallEvent>) {
        let (events, receiver) = mpsc::channel();
        (
            QueuedRequest {
                id,
                frame,
                queue_deadline,
                priority,
                events,
            },
            receiver,
        )
    }

    #[test]
    fn request_queue_is_bounded_and_expired_frames_are_never_sent() {
        // Issue #394: the writer queue must not grow without bound
        // behind a stalled send, and a frame whose write-queue
        // deadline passed while queued must be dropped unsent with
        // its caller notified (issue #508).
        let queue = RequestQueue::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        for id in 0..REQUEST_QUEUE as u64 {
            let (entry, _events) = queued_request(id, Value::Null, deadline, false);
            assert!(queue.enqueue(entry).is_ok());
        }
        let (entry, _events) = queued_request(9999, Value::Null, deadline, true);
        assert!(matches!(
            queue.enqueue(entry),
            Err(EnqueueRequestError::Full)
        ));
        // The expired frame must be dropped by next() itself, not
        // merely cleared by close(): queue an expired frame ahead of
        // a live one and require next() to hand back the live frame
        // and report the expired one as unsent.
        let expired = RequestQueue::new();
        let (entry, expired_events) = queued_request(
            1,
            Value::String("expired".into()),
            std::time::Instant::now() - Duration::from_secs(1),
            false,
        );
        assert!(expired.enqueue(entry).is_ok());
        let (entry, live_events) = queued_request(2, Value::String("live".into()), deadline, false);
        assert!(expired.enqueue(entry).is_ok());
        let handed_back = expired.next().expect("live frame must be handed back");
        assert_eq!(handed_back.frame, Value::String("live".into()));
        assert!(matches!(expired_events.try_recv(), Ok(CallEvent::Unsent)));
        assert!(matches!(live_events.try_recv(), Ok(CallEvent::PickedUp(_))));
        // A caller claiming its frame back after the queue wait
        // expires removes it unsent; claiming a frame the writer
        // already took reports it as no longer queued.
        let claimed = RequestQueue::new();
        let (entry, _events) = queued_request(1, Value::Null, deadline, false);
        assert!(claimed.enqueue(entry).is_ok());
        assert!(matches!(claimed.expire(1), ExpireOutcome::Unsent));
        assert!(matches!(claimed.expire(1), ExpireOutcome::NotQueued));
        let (entry, _events) = queued_request(2, Value::Null, deadline, false);
        assert!(claimed.enqueue(entry).is_ok());
        assert!(claimed.next().is_some());
        assert!(matches!(claimed.expire(2), ExpireOutcome::NotQueued));
        claimed.close();
        // Gone from the lanes on a closed queue proves nothing on
        // its own — not even for an id that was never queued. The
        // caller drains its event channel instead of being told
        // the frame was cleared unsent.
        assert!(matches!(claimed.expire(3), ExpireOutcome::NotQueued));
        // The disconnect race: the writer picks one frame up and
        // starts writing it, then close clears the frame still
        // queued behind it. Expiring the writing frame afterwards
        // must not report it unsent — it may already be on the
        // wire — while close names only the queued frame unsent.
        let race = RequestQueue::new();
        let (entry, writing_events) = queued_request(1, Value::Null, deadline, false);
        assert!(race.enqueue(entry).is_ok());
        let (entry, _queued_events) = queued_request(2, Value::Null, deadline, false);
        assert!(race.enqueue(entry).is_ok());
        let writing = race.next().expect("writer picks up the first frame");
        assert_eq!(writing.id, 1);
        assert_eq!(race.close(), vec![2]);
        assert!(matches!(race.expire(1), ExpireOutcome::NotQueued));
        assert!(matches!(race.expire(2), ExpireOutcome::NotQueued));
        assert!(matches!(
            writing_events.try_recv(),
            Ok(CallEvent::PickedUp(_))
        ));
    }

    #[test]
    fn request_queue_gives_bypass_frames_priority_over_unsent_ordinary_frames() {
        // Issue #508: stop/decide queued behind unsent ordinary
        // frames in pure FIFO order and could expire there. Bypass
        // frames now jump unsent ordinary frames, FIFO within each
        // lane.
        let queue = RequestQueue::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        for (id, name, priority) in [
            (1, "ordinary-1", false),
            (2, "ordinary-2", false),
            (3, "stop", true),
            (4, "decide", true),
            (5, "ordinary-3", false),
        ] {
            let (entry, _events) =
                queued_request(id, Value::String(name.into()), deadline, priority);
            assert!(queue.enqueue(entry).is_ok());
        }
        let order: Vec<Value> = (0..5)
            .map(|_| queue.next().expect("queued frame").frame)
            .collect();
        assert_eq!(
            order,
            vec![
                Value::String("stop".into()),
                Value::String("decide".into()),
                Value::String("ordinary-1".into()),
                Value::String("ordinary-2".into()),
                Value::String("ordinary-3".into()),
            ]
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn unsent_queue_expiry_keeps_the_endpoint_usable() -> Result<()> {
        // Issue #508: an ordinary frame that expires in the write
        // queue behind a stalled send must fail as unsent/retryable
        // without disconnecting, and once the writer drains, later
        // calls on the same endpoint must still work.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let server_stream = listener.accept()?.0;
        let (release_tx, release_rx) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            // Do not read until released, so the large frame stalls
            // the client's writer in send.
            let _ = release_rx.recv();
            if let Ok(mut server) = Channel::new(server_stream, [7; 32]) {
                while let Ok(request) = server.read() {
                    if server
                        .send(&json!({"id": request[0], "result": "ok"}))
                        .is_err()
                    {
                        break;
                    }
                }
            }
        });
        let remote = Arc::new(Remote::new(client)?);
        let stalled_remote = remote.clone();
        let stalled = std::thread::spawn(move || {
            stalled_remote.call_with_budgets::<String>(
                "events",
                json!("x".repeat(30 * 1024 * 1024)),
                Duration::from_secs(30),
                Duration::ZERO,
                Duration::from_secs(5),
            )
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if remote.inner.requests.lock().writing {
                break;
            }
            ensure!(
                std::time::Instant::now() < deadline,
                "writer never picked up the stalled frame"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let error = remote
            .call_with_budgets::<String>(
                "tasks",
                Value::Null,
                Duration::from_secs(30),
                Duration::ZERO,
                Duration::from_millis(300),
            )
            .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("未发送"), "{message}");
        assert!(message.contains("可安全重试"), "{message}");
        assert!(!remote.inner.disconnected.load(Ordering::SeqCst));
        // Let the peer drain: the stalled call completes and the
        // endpoint keeps serving new calls.
        release_tx.send(())?;
        assert_eq!(stalled.join().unwrap()?, "ok");
        let reply: String =
            remote.call_with_timeout("revision", Value::Null, Duration::from_secs(5))?;
        assert_eq!(reply, "ok");
        assert!(!remote.inner.disconnected.load(Ordering::SeqCst));
        Ok(())
    }

    #[cfg(not(windows))]
    #[test]
    fn bypass_frame_jumps_queued_ordinary_and_queue_wait_spares_the_budget() -> Result<()> {
        // Issue #508: with the writer stalled on a large frame, an
        // ordinary frame queues first and a stop second; once the
        // writer drains, stop must be sent before the ordinary
        // frame. The ordinary call also waits in the write queue
        // longer than its whole execution budget and must still
        // succeed, because that budget only starts once the frame
        // is written.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let server_stream = listener.accept()?.0;
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (seen_tx, seen_rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            let _ = release_rx.recv();
            if let Ok(mut server) = Channel::new(server_stream, [7; 32]) {
                while let Ok(request) = server.read() {
                    let _ = seen_tx.send(request[1].as_str().unwrap_or_default().to_string());
                    if server
                        .send(&json!({"id": request[0], "result": "ok"}))
                        .is_err()
                    {
                        break;
                    }
                }
            }
        });
        let remote = Arc::new(Remote::new(client)?);
        let large_remote = remote.clone();
        let large = std::thread::spawn(move || {
            large_remote.call_with_budgets::<String>(
                "events",
                json!("x".repeat(30 * 1024 * 1024)),
                Duration::from_secs(30),
                Duration::ZERO,
                Duration::from_secs(5),
            )
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if remote.inner.requests.lock().writing {
                break;
            }
            ensure!(
                std::time::Instant::now() < deadline,
                "writer never picked up the large frame"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let ordinary_remote = remote.clone();
        let ordinary = std::thread::spawn(move || {
            ordinary_remote.call_with_budgets::<String>(
                "tasks",
                Value::Null,
                Duration::from_secs(2),
                Duration::ZERO,
                Duration::from_secs(15),
            )
        });
        // Queue the ordinary frame first, then stop behind it.
        loop {
            if remote.inner.requests.lock().ordinary.len() == 1 {
                break;
            }
            ensure!(
                std::time::Instant::now() < deadline,
                "ordinary frame never queued"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let stop_remote = remote.clone();
        let stop = std::thread::spawn(move || {
            stop_remote.call_with_budgets::<String>(
                "stop",
                Value::Null,
                Duration::from_secs(10),
                Duration::ZERO,
                Duration::from_secs(15),
            )
        });
        loop {
            if remote.inner.requests.lock().priority.len() == 1 {
                break;
            }
            ensure!(
                std::time::Instant::now() < deadline,
                "stop frame never queued"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        // Hold the writer long enough that the ordinary call's queue
        // wait exceeds its 2-second execution budget.
        std::thread::sleep(Duration::from_secs(3));
        release_tx.send(())?;
        assert_eq!(large.join().unwrap()?, "ok");
        assert_eq!(stop.join().unwrap()?, "ok");
        assert_eq!(ordinary.join().unwrap()?, "ok");
        let seen: Vec<String> = (0..3)
            .map(|_| seen_rx.recv_timeout(Duration::from_secs(10)))
            .collect::<std::result::Result<_, _>>()?;
        assert_eq!(seen, vec!["events", "stop", "tasks"]);
        assert!(!remote.inner.disconnected.load(Ordering::SeqCst));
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
    fn stalled_reply_write_does_not_block_the_read_loop_from_stop() -> Result<()> {
        // Issue #394: with the dispatch queue full, the read loop
        // answered the overflow busy error inline in send_reply,
        // waiting on the writer lock. If a large reply write was
        // stalled on a client that stopped reading, the read loop
        // stopped reading requests entirely — stop/decide included.
        // Replies now go through the writer thread's queue, so
        // enqueueing the busy error never blocks and stop is still
        // read and dispatched while the write is stalled.
        let (huge_tx, huge_rx) = mpsc::channel::<()>();
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let huge_returned = Arc::new(AtomicBool::new(false));
        let dispatch_huge = huge_returned.clone();
        let (mut client, done_rx) = serve_in_background(Duration::from_secs(10), move |request| {
            match request[0].as_str() {
                Some("stop") => {
                    let _ = stop_tx.send(());
                    Ok(json!("stopped"))
                }
                _ if !dispatch_huge.swap(true, Ordering::SeqCst) => {
                    let _ = huge_tx.send(());
                    Ok(json!("x".repeat(30 * 1024 * 1024)))
                }
                _ => {
                    let _ = entered_tx.send(());
                    let _ = release_rx.lock().unwrap().recv();
                    Ok(json!("slow"))
                }
            }
        })?;
        // One huge reply the client never reads: the writer thread
        // stalls inside its write.
        client.send(&json!([0, "archive", null]))?;
        huge_rx.recv_timeout(Duration::from_secs(5))?;
        std::thread::sleep(Duration::from_millis(300));
        // Fill every worker with blocked operations, then the queue.
        for id in 1..=DISPATCH_WORKERS as u64 {
            client.send(&json!([id, "archive", null]))?;
        }
        for _ in 0..DISPATCH_WORKERS {
            entered_rx.recv_timeout(Duration::from_secs(5))?;
        }
        for id in 100..100 + DISPATCH_QUEUE as u64 {
            client.send(&json!([id, "archive", null]))?;
        }
        // Overflow: busy error is queued for the writer thread, and
        // the read loop must still read and dispatch stop behind it.
        client.send(&json!([1000, "archive", null]))?;
        client.send(&json!([1001, "stop", null]))?;
        stop_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| anyhow::anyhow!("stop was not dispatched behind the stalled write"))?;
        drop(client);
        for _ in 0..DISPATCH_WORKERS + DISPATCH_QUEUE + 8 {
            let _ = release_tx.send(());
        }
        let outcome = done_rx.recv_timeout(Duration::from_secs(10))?;
        assert!(outcome.is_err());
        Ok(())
    }

    #[test]
    fn oversize_reply_gets_an_error_frame_instead_of_silence() -> Result<()> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let mut client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let server = Channel::new(listener.accept()?.0, [7; 32])?;
        let (mut writer, _reader) = server.split()?;
        write_reply(&mut writer, 9, Ok(json!("x".repeat(LIMIT + 1))));
        let reply = client.read()?;
        assert_eq!(reply["id"], 9);
        assert!(reply["error"].as_str().unwrap().contains("过大"), "{reply}");
        Ok(())
    }

    #[test]
    fn accepted_session_replaces_the_handshake_timeouts() -> Result<()> {
        // Issues #182/#394: the 8-second handshake write timeout must
        // not leak into the session (a large reply whose write stalled
        // past it died mid-frame), but clearing it entirely left the
        // send phase with no deadline. The session keeps a far larger
        // write stall bound instead.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let worker = std::thread::spawn(move || accept_client(listener, [7; 32]));
        let mut client = Channel::new(TcpStream::connect(address)?, [7; 32])?;
        assert_eq!(client.read()?, json!(["hello", VERSION, PROTOCOL]));
        client.send(&json!(["connect", VERSION, PROTOCOL]))?;
        let server = worker.join().unwrap()?;
        assert_eq!(server.stream.read_timeout()?, None);
        assert_eq!(server.stream.write_timeout()?, Some(SESSION_WRITE_TIMEOUT));
        Ok(())
    }

    #[cfg(not(windows))]
    #[test]
    fn remote_session_replaces_the_handshake_timeouts() -> Result<()> {
        // Client side of issues #182/#394: entering the session
        // through Remote replaces the handshake write timeout with
        // the session write stall bound instead of clearing it.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let _server = Channel::new(listener.accept()?.0, [7; 32])?;
        let remote = Remote::new(client)?;
        assert_eq!(remote.inner.socket.read_timeout()?, None);
        assert_eq!(
            remote.inner.socket.write_timeout()?,
            Some(SESSION_WRITE_TIMEOUT)
        );
        Ok(())
    }

    #[test]
    fn failed_reply_write_shuts_the_connection_down() -> Result<()> {
        // A reply write that fails mid-frame desyncs the stream and its
        // HMAC counters; write_reply must close the socket so the reader
        // loop ends and the client reconnects, instead of queueing more
        // replies onto the corrupt stream (issue #182).
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let _client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let server = Channel::new(listener.accept()?.0, [7; 32])?;
        let (mut writer, mut reader) = server.split()?;
        writer.stream.shutdown(Shutdown::Write)?;
        write_reply(&mut writer, 9, Ok(json!("ok")));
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
    fn reply_queue_overflow_shuts_the_connection_down() -> Result<()> {
        // Issues #313/#394: replies are written by a dedicated thread
        // fed by a bounded queue, so there is no writer lock to poison
        // any more. What must stay fail-closed is a client that stops
        // reading: once the queue fills, the connection is shut down
        // explicitly instead of dropping replies silently and leaving
        // pending calls to hang until their budgets expire. Enqueueing
        // itself never blocks, which is what keeps the read loop
        // reading stop/decide while a write is stalled.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let _client = Channel::new(TcpStream::connect(listener.local_addr()?)?, [7; 32])?;
        let server = Channel::new(listener.accept()?.0, [7; 32])?;
        let (writer, mut reader) = server.split()?;
        // No writer thread draining: the queue fills deterministically.
        let sender = ReplySender::new(writer.stream.try_clone()?);
        let started = std::time::Instant::now();
        for id in 0..=REPLY_QUEUE as u64 {
            sender.send_reply(id, Ok(json!("ok")));
        }
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "enqueueing replies blocked for {:?}",
            started.elapsed()
        );
        assert!(sender.lock().broken);
        assert!(reader.read().is_err());
        // Later replies stay a no-op on the broken queue.
        sender.send_reply(9999, Ok(json!("ok")));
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
        let (mut writer, _reader) = server.split()?;
        writer.stream.shutdown(Shutdown::Write)?;
        write_reply(&mut writer, 9, Ok(json!("ok")));
        assert!(writer.broken);
        assert_eq!(writer.counter, 0);
        write_reply(&mut writer, 10, Ok(json!("ok")));
        assert!(writer.broken);
        assert_eq!(writer.counter, 0);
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
        let (mut writer, mut reader) = server.split()?;
        writer.stream.shutdown(Shutdown::Write)?;
        write_reply(&mut writer, 9, Ok(json!("x".repeat(LIMIT + 1))));
        assert!(writer.broken);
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
