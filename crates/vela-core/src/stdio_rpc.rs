//! Bounded JSON-RPC stdio reading shared by the MCP client and the ACP
//! adapter host.
//!
//! Both peers are external processes whose output is untrusted: a runaway
//! or malicious server/adapter must not be able to exhaust memory by
//! emitting one endless line, nor grow an unbounded queue while the
//! consumer is busy (e.g. waiting on a permission approval). Each line is
//! capped at [`MAX_LINE_BYTES`], the hand-off channel is bounded so a
//! flooding peer blocks on its stdout pipe instead of in our heap, and a
//! line past the cap (or invalid UTF-8) terminates the stream with an
//! explicit error delivered to the consumer rather than a silent exit.

use serde_json::Value;
use std::{
    io::{BufRead, Read},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

/// Largest single JSON-RPC line accepted from an MCP server or ACP
/// adapter. Generous enough for tool results such as Playwright page
/// snapshots or a large `write_file` rawInput, small enough that the
/// bounded queue below stays a sane worst case.
pub(crate) const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;

/// Messages buffered between the reader thread and the consumer. When
/// full, the reader blocks and the peer feels pipe backpressure.
pub(crate) const CHANNEL_CAPACITY: usize = 32;

/// One parsed message, or the fatal stream error that ended reading.
pub(crate) type Message = Result<Value, String>;

/// Consumer end of the reader channel. Dropping it sets the shared
/// `consumer_gone` flag the reader (and stderr drain) threads poll:
/// non-JSON lines never touch the channel, so a failed `send` alone
/// cannot tell the reader the consumer is gone, and a descendant
/// flooding the pipe with non-JSON lines would otherwise keep a
/// detached reader looping forever after teardown (issue #380).
/// std's `mpsc` has no stable `is_disconnected`, hence the flag.
pub(crate) struct MessageReceiver {
    inner: mpsc::Receiver<Message>,
    consumer_gone: Arc<AtomicBool>,
}

impl MessageReceiver {
    /// Blocking receive; production consumers poll with
    /// [`Self::recv_timeout`], tests use this.
    #[cfg(test)]
    pub(crate) fn recv(&self) -> Result<Message, mpsc::RecvError> {
        self.inner.recv()
    }

    pub(crate) fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> Result<Message, mpsc::RecvTimeoutError> {
        self.inner.recv_timeout(timeout)
    }

    /// The flag set when this receiver is dropped, for the stderr
    /// drain thread of the same peer (see [`spawn_drain`]).
    pub(crate) fn consumer_gone_signal(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.consumer_gone)
    }
}

impl Drop for MessageReceiver {
    fn drop(&mut self) {
        self.consumer_gone.store(true, Ordering::Relaxed);
    }
}

/// Read one `\n`-terminated line with a byte cap. Returns `Ok(None)` at
/// clean EOF, `Err` when the line exceeds `limit` bytes (terminator not
/// counted) or is not valid UTF-8. A final line without a terminator is
/// accepted when within the limit, matching `BufRead::lines`.
fn read_bounded_line(reader: &mut impl BufRead, limit: usize) -> Result<Option<String>, String> {
    let mut bytes = Vec::new();
    // Read at most limit + 2 bytes: the longest acceptable line is
    // `limit` bytes plus a "\r\n" terminator, so anything beyond that is
    // provably over the cap without buffering the whole line.
    let read = reader
        .by_ref()
        .take((limit + 2) as u64)
        .read_until(b'\n', &mut bytes)
        .map_err(|error| format!("读取输出失败：{error}"))?;
    if read == 0 {
        return Ok(None);
    }
    let terminated = bytes.last() == Some(&b'\n');
    if terminated {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
    if bytes.len() > limit {
        return Err(format!(
            "单行输出超过 {} MiB 上限，已断开连接",
            limit / (1024 * 1024)
        ));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| "输出不是有效 UTF-8，已断开连接".to_string())
}

/// Spawn the reader thread for a peer's stdout. Non-JSON lines are
/// skipped (peers may print banners); a fatal line error is delivered as
/// the final `Err` message before the channel closes. `label` prefixes
/// that error, e.g. `"MCP 服务器"`.
pub(crate) fn spawn_reader(
    mut stdout: impl BufRead + Send + 'static,
    label: &'static str,
) -> (MessageReceiver, thread::JoinHandle<()>) {
    let (sender, inner) = mpsc::sync_channel(CHANNEL_CAPACITY);
    let consumer_gone = Arc::new(AtomicBool::new(false));
    let reader_gone = Arc::clone(&consumer_gone);
    let reader = thread::spawn(move || loop {
        match read_bounded_line(&mut stdout, MAX_LINE_BYTES) {
            Ok(Some(line)) => {
                // Checked on every line, not just before `send`:
                // skipped non-JSON lines never reach the channel, so
                // without this a non-JSON flood keeps the thread
                // looping long after the consumer dropped the
                // receiver in teardown (issue #380).
                if reader_gone.load(Ordering::Relaxed) {
                    break;
                }
                if let Ok(value) = serde_json::from_str(&line) {
                    if sender.send(Ok(value)).is_err() {
                        break;
                    }
                }
            }
            Ok(None) => break,
            Err(error) => {
                let _ = sender.send(Err(format!("{label}{error}")));
                break;
            }
        }
    });
    (
        MessageReceiver {
            inner,
            consumer_gone,
        },
        reader,
    )
}

/// Spawn the drain thread for a peer's stderr: discard everything so a
/// chatty peer never blocks on a full stderr pipe. The thread stops
/// at EOF/error, or once `consumer_gone` is set (the peer's
/// [`MessageReceiver`] was dropped in teardown) and the next chunk
/// arrives, so a descendant flooding stderr cannot keep a detached
/// drain looping forever either (issue #380). A silent pipe still
/// leaves it blocked in `read`, detached but burning no CPU.
pub(crate) fn spawn_drain(
    mut pipe: impl Read + Send + 'static,
    consumer_gone: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        while !consumer_gone.load(Ordering::Relaxed) {
            match pipe.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    })
}

/// How long process teardown waits for the stdout/stderr reader threads
/// to reach EOF after the direct child is terminated. A descendant that
/// escaped the job/process group and inherited the pipes can hold them
/// open indefinitely, so past this grace the readers are detached
/// instead of joined (issue #166, same caliber as the verify pipe
/// drain grace in `jobs`).
pub(crate) const READER_JOIN_GRACE: Duration = Duration::from_secs(2);

/// Join `readers`, but never wait past `grace` in total: a reader still
/// blocked after the deadline (descendant holding its pipe, so no EOF)
/// is detached by dropping its handle. The detached thread ends on its
/// own when the pipe finally closes or errors, or — once the consumer
/// dropped its [`MessageReceiver`] before joining, as teardown does —
/// when the next line/chunk arrives and it sees the consumer is gone
/// (issue #380); at most one such thread per pipe is left behind, and
/// teardown itself always returns.
pub(crate) fn join_readers_bounded(readers: Vec<thread::JoinHandle<()>>, grace: Duration) {
    let deadline = Instant::now() + grace;
    for reader in readers {
        while !reader.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if reader.is_finished() {
            let _ = reader.join();
        }
        // Not finished: drop the handle and detach rather than hang
        // teardown (and, for MCP, the task's `entry.mcp` bookkeeping)
        // on a pipe a descendant may hold forever.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn read_all(input: &[u8], limit: usize) -> Vec<Result<Option<String>, String>> {
        let mut reader = Cursor::new(input.to_vec());
        let mut lines = Vec::new();
        loop {
            let line = read_bounded_line(&mut reader, limit);
            let done = !matches!(line, Ok(Some(_)));
            lines.push(line);
            if done {
                return lines;
            }
        }
    }

    #[test]
    fn lines_within_limit_pass_through() {
        let lines = read_all(b"{\"a\":1}\r\n{\"b\":2}\n{\"c\":3}", 16);
        assert_eq!(
            lines,
            vec![
                Ok(Some("{\"a\":1}".to_string())),
                Ok(Some("{\"b\":2}".to_string())),
                Ok(Some("{\"c\":3}".to_string())),
                Ok(None),
            ]
        );
    }

    #[test]
    fn line_exactly_at_limit_is_accepted() {
        let exact = "x".repeat(16);
        let lines = read_all(format!("{exact}\n").as_bytes(), 16);
        assert_eq!(lines, vec![Ok(Some(exact)), Ok(None)]);
        // Exactly at the limit with CRLF, and as an unterminated tail.
        let exact = "x".repeat(16);
        assert_eq!(
            read_all(format!("{exact}\r\n").as_bytes(), 16)[0],
            Ok(Some(exact.clone()))
        );
        assert_eq!(read_all(exact.as_bytes(), 16)[0], Ok(Some(exact)));
    }

    #[test]
    fn line_over_limit_is_rejected_without_buffering_it_all() {
        let over = "x".repeat(17);
        let lines = read_all(format!("{over}\n{{\"ok\":true}}\n").as_bytes(), 16);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].as_ref().unwrap_err().contains("上限"));
        // Unterminated over-limit tail (peer never sends a newline).
        let lines = read_all("x".repeat(10_000).as_bytes(), 16);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].as_ref().unwrap_err().contains("上限"));
        // One byte over, unterminated: still over.
        let lines = read_all("x".repeat(17).as_bytes(), 16);
        assert!(lines[0].is_err());
    }

    #[test]
    fn invalid_utf8_is_a_stream_error() {
        let lines = read_all(b"\xff\xfe\n", 16);
        assert!(lines[0].as_ref().unwrap_err().contains("UTF-8"));
    }

    #[test]
    fn reader_skips_non_json_and_reports_oversize_once() {
        let mut input = b"banner text\n{\"id\":1}\n".to_vec();
        input.extend(std::iter::repeat_n(b'x', MAX_LINE_BYTES + 1));
        input.push(b'\n');
        let (messages, reader) = spawn_reader(Cursor::new(input), "测试对端");
        assert_eq!(messages.recv().unwrap().unwrap()["id"], 1);
        let error = messages.recv().unwrap().unwrap_err();
        assert!(error.starts_with("测试对端"), "{error}");
        assert!(error.contains("上限"), "{error}");
        // Channel closes after the fatal error.
        assert!(messages.recv().is_err());
        reader.join().unwrap();
    }

    #[test]
    fn reader_channel_is_bounded() {
        // More messages than the capacity with no consumer: the reader
        // must block instead of queueing everything.
        let mut input = Vec::new();
        for id in 0..CHANNEL_CAPACITY + 8 {
            input.extend(format!("{{\"id\":{id}}}\n").into_bytes());
        }
        let (messages, reader) = spawn_reader(Cursor::new(input), "测试对端");
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!reader.is_finished());
        for id in 0..CHANNEL_CAPACITY + 8 {
            assert_eq!(messages.recv().unwrap().unwrap()["id"], id);
        }
        reader.join().unwrap();
    }

    #[test]
    fn join_readers_bounded_detaches_a_reader_that_never_ends() {
        // A reader blocked forever (descendant holding the pipe, no EOF)
        // must not hang teardown: it is detached once the grace expires.
        let (release, released) = mpsc::channel::<()>();
        let stuck = thread::spawn(move || {
            let _ = released.recv();
        });
        let finished = thread::spawn(|| {});
        let started = Instant::now();
        join_readers_bounded(vec![finished, stuck], Duration::from_millis(200));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "join took {:?}",
            started.elapsed()
        );
        // Let the detached thread end so the test process stays clean.
        let _ = release.send(());
    }

    #[test]
    fn dropping_the_receiver_unblocks_a_reader_stuck_on_a_full_queue() {
        // Teardown drops the message receiver before joining: a reader
        // blocked sending into the full bounded queue then fails its
        // send and exits, instead of waiting for a consumer that is
        // already gone.
        let mut input = Vec::new();
        for id in 0..CHANNEL_CAPACITY + 8 {
            input.extend(format!("{{\"id\":{id}}}\n").into_bytes());
        }
        let (messages, reader) = spawn_reader(Cursor::new(input), "测试对端");
        std::thread::sleep(Duration::from_millis(100));
        assert!(!reader.is_finished(), "reader should be blocked on send");
        drop(messages);
        let started = Instant::now();
        join_readers_bounded(vec![reader], Duration::from_secs(5));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "reader did not unblock after receiver drop: {:?}",
            started.elapsed()
        );
    }

    /// Endless non-JSON lines, like a descendant flooding the pipe
    /// with log output after teardown: never EOF, never a JSON line
    /// whose failed `send` could end the reader thread.
    struct NonJsonFlood;

    impl Read for NonJsonFlood {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let line = b"banner text\n";
            let count = buffer.len().min(line.len());
            buffer[..count].copy_from_slice(&line[..count]);
            Ok(count)
        }
    }

    impl BufRead for NonJsonFlood {
        fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
            Ok(b"banner text\n")
        }

        fn consume(&mut self, _amount: usize) {}
    }

    /// Endless bytes for the stderr drain, same idea as above.
    struct ByteFlood;

    impl Read for ByteFlood {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            buffer.fill(b'x');
            Ok(buffer.len())
        }
    }

    fn assert_finishes_within(handle: thread::JoinHandle<()>, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while !handle.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(handle.is_finished(), "thread did not exit in {timeout:?}");
        handle.join().unwrap();
    }

    #[test]
    fn dropping_the_receiver_stops_a_reader_flooded_with_non_json() {
        // Issue #380: skipped non-JSON lines never touch the channel,
        // so before the consumer-gone flag this thread looped forever
        // after teardown dropped the receiver.
        let (messages, reader) = spawn_reader(NonJsonFlood, "测试对端");
        thread::sleep(Duration::from_millis(50));
        assert!(
            !reader.is_finished(),
            "reader should keep skipping banners while the consumer lives"
        );
        drop(messages);
        assert_finishes_within(reader, Duration::from_secs(5));
    }

    #[test]
    fn dropping_the_receiver_stops_a_flooded_stderr_drain() {
        let (messages, reader) = spawn_reader(Cursor::new(Vec::new()), "测试对端");
        let drain = spawn_drain(ByteFlood, messages.consumer_gone_signal());
        thread::sleep(Duration::from_millis(50));
        assert!(
            !drain.is_finished(),
            "drain should run while consumer lives"
        );
        drop(messages);
        assert_finishes_within(drain, Duration::from_secs(5));
        reader.join().unwrap();
    }
}
