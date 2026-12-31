use crate::{workspace, Core};
use anyhow::{bail, ensure, Context, Result};
use base64::Engine as _;
use serde_json::json;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    num::NonZeroU16,
    os::windows::process::CommandExt,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use vt100::Parser;

/// helper 必须在此期限内输出首行启动响应，否则视为挂起并回收子进程。
const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
/// helper 首行启动响应的长度上限（字节），超限视为协议异常。
const MAX_STARTUP_LINE: usize = 64 * 1024;
/// helper 必须在此期限内确认 resize，否则无法知道 ConPTY 实际尺寸，
/// 按终端已结束处理并回收 helper（issue #327），不让 parser 与
/// ConPTY 尺寸静默分叉。
const RESIZE_ACK_TIMEOUT: Duration = Duration::from_secs(5);
/// helper 经 stderr 回的确认帧单行长度上限（字节）。
const MAX_ACK_LINE: usize = 64 * 1024;

/// 终端存活状态与待确认的 resize。stdout 是终端原始输出、不能混入
/// 控制帧，helper 的 resize 确认走 stderr：成功回
/// `{"resize_ack":<id>,"ok":true}`，失败回带 error 的同形帧且
/// helper 不退出。stdout/stderr 任一 EOF 都说明 helper 已退出，
/// 标记 exited 并唤醒全部待确认 resize（issue #327）。
struct TerminalState {
    exited: AtomicBool,
    next_resize_id: AtomicU64,
    pending_resizes: Mutex<HashMap<u64, mpsc::Sender<std::result::Result<(), String>>>>,
}

impl TerminalState {
    fn new() -> Self {
        Self {
            exited: AtomicBool::new(false),
            next_resize_id: AtomicU64::new(1),
            pending_resizes: Mutex::new(HashMap::new()),
        }
    }

    fn is_exited(&self) -> bool {
        self.exited.load(Ordering::SeqCst)
    }

    /// 标记已退出并让全部待确认 resize 立即失败，不等各自超时。
    fn mark_exited(&self) {
        self.exited.store(true, Ordering::SeqCst);
        if let Ok(mut pending) = self.pending_resizes.lock() {
            for (_, sender) in pending.drain() {
                let _ = sender.send(Err("终端已结束".to_owned()));
            }
        }
    }

    fn register_resize(&self) -> Result<(u64, mpsc::Receiver<std::result::Result<(), String>>)> {
        let id = self.next_resize_id.fetch_add(1, Ordering::SeqCst);
        let (sender, receiver) = mpsc::channel();
        self.pending_resizes
            .lock()
            .map_err(|_| anyhow::anyhow!("终端确认锁异常"))?
            .insert(id, sender);
        // 与 mark_exited 的 drain 竞态：插入在 drain 之后时这里能看到
        // exited 并自行撤销；插入在 drain 之前时 drain 会送失败帧。
        if self.is_exited() {
            self.forget_resize(id);
            bail!("终端已结束");
        }
        Ok((id, receiver))
    }

    fn forget_resize(&self, id: u64) {
        if let Ok(mut pending) = self.pending_resizes.lock() {
            pending.remove(&id);
        }
    }

    /// 分发一帧确认；不是确认帧或 id 无待确认者时忽略（stderr 上
    /// 还可能有 helper 的其他诊断输出，照常排空即可）。
    fn dispatch_ack(&self, line: &[u8]) {
        let Some((id, result)) = parse_resize_ack(line) else {
            return;
        };
        let sender = self
            .pending_resizes
            .lock()
            .ok()
            .and_then(|mut pending| pending.remove(&id));
        if let Some(sender) = sender {
            let _ = sender.send(result);
        }
    }
}

fn parse_resize_ack(line: &[u8]) -> Option<(u64, std::result::Result<(), String>)> {
    let frame: serde_json::Value = serde_json::from_slice(line).ok()?;
    let id = frame.get("resize_ack")?.as_u64()?;
    if frame.get("ok")?.as_bool()? {
        Some((id, Ok(())))
    } else {
        let error = frame
            .get("error")
            .and_then(|error| error.as_str())
            .filter(|error| !error.is_empty())
            .unwrap_or("终端尺寸调整失败");
        Some((id, Err(error.chars().take(500).collect())))
    }
}

/// 排空 helper stderr 并分发 resize 确认帧；EOF/读错误即 helper
/// 已退出，标记状态让待确认 resize 与后续操作立即失败。
fn read_ack_lines(pipe: impl Read, state: Arc<TerminalState>) {
    let mut reader = BufReader::new(pipe);
    loop {
        let mut line = Vec::new();
        match (&mut reader)
            .take(MAX_ACK_LINE as u64 + 1)
            .read_until(b'\n', &mut line)
        {
            Ok(0) | Err(_) => break,
            Ok(_) => state.dispatch_ack(&line),
        }
    }
    state.mark_exited();
}

pub struct Terminal {
    pid: u32,
    stdin: Mutex<Option<ChildStdin>>,
    parser: Arc<Mutex<Parser>>,
    child: Mutex<Option<Child>>,
    reader: Mutex<Option<JoinHandle<()>>>,
    errors: Mutex<Option<JoinHandle<()>>>,
    state: Arc<TerminalState>,
    /// 串行化 resize：确认按序号对应，并发 resize 依次生效，
    /// parser 尺寸与 ConPTY 不会交叉分叉。
    resize_lock: Mutex<()>,
}

fn terminal_dimension(value: u16) -> Result<NonZeroU16> {
    NonZeroU16::new(value)
        .filter(|dimension| (2..=500).contains(&dimension.get()))
        .context("终端尺寸无效")
}

impl Terminal {
    pub fn open(core: &Arc<Core>, task: &crate::Task, rows: u16, cols: u16) -> Result<Self> {
        let rows = terminal_dimension(rows)?;
        let cols = terminal_dimension(cols)?;
        let config = if task.managed {
            core.trusted_config(&task.repo)?
        } else {
            workspace::Config::default()
        };
        let mut command = Command::new(workspace::helper()?);
        // The terminal shell must not inherit desktop credentials; only
        // the whitelist plus the explicit task environment below pass.
        // It is the user's own shell, so it gets the Trusted tier
        // (ssh-agent, display, PSModulePath, gh/glab config, issue #274).
        workspace::sanitize_child_env_with_tier(&mut command, workspace::ChildEnvTier::Trusted);
        command
            .args([
                "terminal",
                &std::process::id().to_string(),
                &task.path.to_string_lossy(),
                &rows.to_string(),
                &cols.to_string(),
            ])
            .current_dir(&task.path)
            .envs(config.environment(task))
            .env("LANG", "C.UTF-8")
            .env("LC_ALL", "C.UTF-8")
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().context("无法启动终端")?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            reap(&mut child);
            bail!("终端管道不可用");
        };
        let state = Arc::new(TerminalState::new());
        // 先排空 stderr（同时分发 resize 确认帧），避免 helper 在输出
        // 首行前因 stderr 管道写满而阻塞。
        let ack_state = state.clone();
        let errors = thread::spawn(move || read_ack_lines(stderr, ack_state));
        let stdout = BufReader::new(stdout);
        let (line, stdout) = match read_startup_line(stdout, STARTUP_TIMEOUT) {
            Ok(startup) => startup,
            Err(error) => {
                reap(&mut child);
                return Err(error);
            }
        };
        let pid = match parse_pid(&line) {
            Ok(pid) => pid,
            Err(error) => {
                reap(&mut child);
                return Err(error);
            }
        };
        let parser = Arc::new(Mutex::new(Parser::new(rows, cols, 2000)));
        let output = parser.clone();
        let reader_state = state.clone();
        let reader = thread::spawn(move || {
            let mut stdout = stdout;
            let mut buffer = [0u8; 8192];
            while let Ok(count) = stdout.read(&mut buffer) {
                if count == 0 {
                    break;
                }
                if let Ok(mut parser) = output.lock() {
                    parser.process(&buffer[..count]);
                }
            }
            // 输出管道关闭即 helper 已退出：不再让 snapshot 读陈旧
            // parser 内容冒充存活终端（issue #327）。
            reader_state.mark_exited();
        });
        Ok(Self {
            pid,
            stdin: Mutex::new(Some(stdin)),
            parser,
            child: Mutex::new(Some(child)),
            reader: Mutex::new(Some(reader)),
            errors: Mutex::new(Some(errors)),
            state,
            resize_lock: Mutex::new(()),
        })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn is_exited(&self) -> bool {
        self.state.is_exited()
    }

    fn ensure_alive(&self) -> Result<()> {
        ensure!(!self.is_exited(), "终端已结束，请重新打开");
        Ok(())
    }

    pub fn write(&self, bytes: &[u8]) -> Result<()> {
        self.ensure_alive()?;
        let message = json!({"data":base64::engine::general_purpose::STANDARD.encode(bytes)});
        let mut input = self
            .stdin
            .lock()
            .map_err(|_| anyhow::anyhow!("终端输入锁异常"))?;
        let input = input.as_mut().context("终端已关闭")?;
        if let Err(error) = writeln!(input, "{message}").and_then(|()| input.flush()) {
            // 写不进 helper stdin 说明 helper 已不在：标记已结束，
            // 后续操作与状态投影不再把死终端当存活（issue #327）。
            self.state.mark_exited();
            return Err(error).context("终端写入失败，终端已结束");
        }
        Ok(())
    }

    pub fn resize(&self, rows: u16, cols: u16) -> Result<()> {
        self.resize_with_timeout(rows, cols, RESIZE_ACK_TIMEOUT)
    }

    fn resize_with_timeout(&self, rows: u16, cols: u16, timeout: Duration) -> Result<()> {
        let rows = terminal_dimension(rows)?;
        let cols = terminal_dimension(cols)?;
        self.ensure_alive()?;
        let _resize = self
            .resize_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("终端尺寸锁异常"))?;
        self.ensure_alive()?;
        let (id, receiver) = self.state.register_resize()?;
        let message = json!({"resize":true,"id":id,"rows":rows,"cols":cols});
        let written = {
            let mut input = self
                .stdin
                .lock()
                .map_err(|_| anyhow::anyhow!("终端输入锁异常"))?;
            match input.as_mut() {
                Some(input) => writeln!(input, "{message}").and_then(|()| input.flush()),
                None => {
                    self.state.forget_resize(id);
                    bail!("终端已关闭");
                }
            }
        };
        if let Err(error) = written {
            self.state.forget_resize(id);
            self.state.mark_exited();
            return Err(error).context("终端尺寸调整失败，终端已结束");
        }
        // 确认前不改 parser 尺寸：helper 失败时尺寸保持原样且错误
        // 如实返回，不再假成功（issue #327）。
        match receiver.recv_timeout(timeout) {
            Ok(Ok(())) => {
                self.parser
                    .lock()
                    .map_err(|_| anyhow::anyhow!("终端解析锁异常"))?
                    .screen_mut()
                    .set_size(rows, cols);
                Ok(())
            }
            Ok(Err(error)) => bail!("{error}"),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.state.forget_resize(id);
                // helper 可能迟到才应用新尺寸，parser 已无法与之
                // 对齐：回收 helper 并按已结束处理，逼重新打开，
                // 不留尺寸分叉的半死终端。
                self.terminate();
                bail!("终端尺寸调整无确认，终端已结束，请重新打开");
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.state.mark_exited();
                bail!("终端已结束，请重新打开");
            }
        }
    }

    pub fn snapshot(&self) -> Result<String> {
        self.ensure_alive()?;
        Ok(self
            .parser
            .lock()
            .map_err(|_| anyhow::anyhow!("终端解析锁异常"))?
            .screen()
            .contents())
    }

    pub fn frame(&self) -> Result<Option<crate::TerminalFrame>> {
        self.ensure_alive()?;
        let parser = self
            .parser
            .lock()
            .map_err(|_| anyhow::anyhow!("终端解析锁异常"))?;
        Ok(crate::TerminalFrame::from_screen(parser.screen()))
    }

    pub fn size(&self) -> Result<(u16, u16)> {
        self.ensure_alive()?;
        let parser = self
            .parser
            .lock()
            .map_err(|_| anyhow::anyhow!("终端解析锁异常"))?;
        let (rows, cols) = parser.screen().size();
        Ok((rows.get(), cols.get()))
    }

    /// 标记已结束并回收 helper（确认超时等无法对齐状态时）。
    fn terminate(&self) {
        self.state.mark_exited();
        if let Ok(mut child) = self.child.lock() {
            if let Some(mut child) = child.take() {
                reap(&mut child);
            }
        }
    }

    pub fn close(&self) {
        self.state.mark_exited();
        // 写线程可能正堵在满管道上持 stdin 锁：拿不到锁就跳过
        // Ctrl-C，直接杀 helper 让写线程以错误退出，不楔死关闭。
        if let Ok(mut input) = self.stdin.try_lock() {
            if let Some(mut input) = input.take() {
                let _ = input.write_all(b"\x03");
            }
        }
        self.terminate();
        if let Ok(mut reader) = self.reader.lock() {
            if let Some(reader) = reader.take() {
                let _ = reader.join();
            }
        }
        if let Ok(mut errors) = self.errors.lock() {
            if let Some(errors) = errors.take() {
                let _ = errors.join();
            }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // 任何未走 close() 的释放路径（启动后写事件失败、竞态下被丢弃等）
        // 都必须回收 helper，避免 helper 与其 shell 成为孤儿。kill 失败
        // （进程已退出）忽略；读线程随管道关闭自行退出，不在此 join 以免
        // 孙进程仍持有管道时阻塞释放方。
        self.state.mark_exited();
        if let Ok(child) = self.child.get_mut() {
            if let Some(mut child) = child.take() {
                reap(&mut child);
            }
        }
    }
}

fn reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// 带超时与长度上限地读取 helper 首行启动响应。读取在独立线程进行，
/// 超时后调用方 kill 子进程即可让该线程随管道关闭退出；成功时原样
/// 交还 reader，保留其已缓冲的首行之后的终端输出。
fn read_startup_line<R>(mut reader: R, timeout: Duration) -> Result<(String, R)>
where
    R: BufRead + Send + 'static,
{
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut line = String::new();
        let result = (&mut reader)
            .take(MAX_STARTUP_LINE as u64 + 1)
            .read_line(&mut line)
            .map(|_| line);
        let _ = sender.send((result, reader));
    });
    match receiver.recv_timeout(timeout) {
        Ok((Ok(line), reader)) => {
            ensure!(!line.is_empty(), "终端启动响应为空");
            ensure!(line.len() <= MAX_STARTUP_LINE, "终端启动响应过长");
            Ok((line, reader))
        }
        Ok((Err(error), _)) => Err(error).context("读取终端启动响应失败"),
        Err(mpsc::RecvTimeoutError::Timeout) => bail!("终端启动超时"),
        Err(mpsc::RecvTimeoutError::Disconnected) => bail!("终端启动响应中断"),
    }
}

fn parse_pid(line: &str) -> Result<u32> {
    let info: serde_json::Value = serde_json::from_str(line).context("终端启动响应无效")?;
    let pid = info["pid"].as_u64().context("终端缺少进程编号")?;
    u32::try_from(pid).context("终端进程编号超出范围")
}

#[cfg(test)]
fn drain(mut pipe: impl Read) {
    let mut buffer = [0u8; 8192];
    while pipe.read(&mut buffer).is_ok_and(|count| count > 0) {}
}

pub fn process_alive(pid: u32) -> bool {
    let mut command = Command::new("tasklist");
    workspace::sanitize_child_env(&mut command);
    let output = command
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .creation_flags(0x08000000)
        .output();
    output
        .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\"")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::time::Instant;

    #[test]
    fn parse_pid_accepts_u32_and_rejects_overflow_or_missing() {
        assert_eq!(parse_pid("{\"pid\":42}\n").unwrap(), 42);
        assert_eq!(
            parse_pid(&format!("{{\"pid\":{}}}", u32::MAX)).unwrap(),
            u32::MAX
        );
        let overflow = format!("{{\"pid\":{}}}", u64::from(u32::MAX) + 1);
        assert!(parse_pid(&overflow).is_err());
        assert!(parse_pid("{}").is_err());
        assert!(parse_pid("not json").is_err());
    }

    #[test]
    fn startup_line_is_bounded_and_preserves_buffered_output() {
        let reader = Cursor::new(b"{\"pid\":7}\nshell-output".to_vec());
        let (line, mut reader) = read_startup_line(reader, Duration::from_secs(5)).unwrap();
        assert_eq!(line, "{\"pid\":7}\n");
        let mut rest = String::new();
        reader.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "shell-output");

        let oversized = Cursor::new(vec![b'x'; MAX_STARTUP_LINE + 1]);
        assert!(read_startup_line(oversized, Duration::from_secs(5)).is_err());

        let empty = Cursor::new(Vec::new());
        assert!(read_startup_line(empty, Duration::from_secs(5)).is_err());
    }

    struct BlockingReader(mpsc::Receiver<()>);

    impl Read for BlockingReader {
        fn read(&mut self, _buffer: &mut [u8]) -> std::io::Result<usize> {
            let _ = self.0.recv();
            Ok(0)
        }
    }

    impl BufRead for BlockingReader {
        fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
            let _ = self.0.recv();
            Ok(&[])
        }

        fn consume(&mut self, _amount: usize) {}
    }

    #[test]
    fn startup_line_times_out_when_helper_hangs() {
        let (release, receiver) = mpsc::channel::<()>();
        let started = Instant::now();
        let result = read_startup_line(BlockingReader(receiver), Duration::from_millis(50));
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
        drop(release);
    }

    /// 以不读 stdin 的长睡进程冒充 helper：resize 帧写得进管道
    /// 缓冲，确认由测试经 dispatch_ack 注入或不注入（超时）。
    fn fake_terminal() -> Terminal {
        let mut child = Command::new("cmd")
            .args(["/C", "ping -n 30 127.0.0.1 > nul"])
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let state = Arc::new(TerminalState::new());
        let ack_state = state.clone();
        Terminal {
            pid,
            stdin: Mutex::new(Some(stdin)),
            parser: Arc::new(Mutex::new(Parser::new(
                terminal_dimension(20).unwrap(),
                terminal_dimension(80).unwrap(),
                2000,
            ))),
            child: Mutex::new(Some(child)),
            reader: Mutex::new(Some(thread::spawn(move || drain(stdout)))),
            errors: Mutex::new(Some(thread::spawn(move || {
                read_ack_lines(stderr, ack_state)
            }))),
            state,
            resize_lock: Mutex::new(()),
        }
    }

    fn parser_size(terminal: &Terminal) -> (u16, u16) {
        let (rows, cols) = terminal.parser.lock().unwrap().screen().size();
        (rows.get(), cols.get())
    }

    /// 在 resize 线程注册待确认项后注入确认帧（首个序号为 1）。
    fn ack_first_resize(terminal: &Arc<Terminal>, frame: &'static [u8]) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let pending = terminal
                .state
                .pending_resizes
                .lock()
                .unwrap()
                .contains_key(&1);
            if pending {
                terminal.state.dispatch_ack(frame);
                return;
            }
            assert!(Instant::now() < deadline, "resize 未注册待确认项");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn terminal_dimension_preserves_the_supported_range() {
        for value in [0, 1, 501, u16::MAX] {
            assert_eq!(
                terminal_dimension(value).unwrap_err().to_string(),
                "终端尺寸无效"
            );
        }
        for value in [2, 500] {
            assert_eq!(terminal_dimension(value).unwrap().get(), value);
        }
    }

    #[test]
    fn resize_applies_parser_size_only_after_helper_ack() {
        let terminal = Arc::new(fake_terminal());
        let resizing = {
            let terminal = terminal.clone();
            thread::spawn(move || terminal.resize_with_timeout(30, 100, Duration::from_secs(5)))
        };
        // 确认前 parser 尺寸不变。
        ack_first_resize(&terminal, br#"{"resize_ack":1,"ok":true}"#);
        resizing.join().unwrap().unwrap();
        assert_eq!(parser_size(&terminal), (30, 100));
        assert!(!terminal.is_exited());
        terminal.close();
    }

    #[test]
    fn resize_failure_keeps_parser_size_and_terminal_alive() {
        let terminal = Arc::new(fake_terminal());
        let resizing = {
            let terminal = terminal.clone();
            thread::spawn(move || terminal.resize_with_timeout(30, 100, Duration::from_secs(5)))
        };
        ack_first_resize(
            &terminal,
            br#"{"resize_ack":1,"ok":false,"error":"ResizePseudoConsole failed"}"#,
        );
        let error = resizing.join().unwrap().unwrap_err().to_string();
        assert!(error.contains("ResizePseudoConsole"), "{error}");
        assert_eq!(parser_size(&terminal), (20, 80));
        assert!(!terminal.is_exited(), "resize 失败不得杀死终端");
        terminal.close();
    }

    #[test]
    fn resize_without_ack_times_out_and_marks_terminal_exited() {
        let terminal = fake_terminal();
        let pid = terminal.pid();
        let error = terminal
            .resize_with_timeout(30, 100, Duration::from_millis(100))
            .unwrap_err()
            .to_string();
        assert!(error.contains("无确认"), "{error}");
        assert_eq!(parser_size(&terminal), (20, 80));
        assert!(terminal.is_exited());
        assert!(terminal.snapshot().is_err(), "已结束终端不得服务陈旧快照");
        let deadline = Instant::now() + Duration::from_secs(5);
        while process_alive(pid) {
            assert!(Instant::now() < deadline, "超时后 helper 未回收：{pid}");
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn helper_exit_wakes_pending_resize_and_rejects_new_ops() {
        let state = TerminalState::new();
        let (_id, receiver) = state.register_resize().unwrap();
        state.mark_exited();
        assert_eq!(receiver.recv().unwrap().unwrap_err(), "终端已结束");
        assert!(state.register_resize().is_err());
        // 非确认帧与未知序号不误分发。
        state.dispatch_ack(b"helper diagnostic\n");
        state.dispatch_ack(br#"{"resize_ack":99,"ok":true}"#);
        assert_eq!(
            parse_resize_ack(br#"{"resize_ack":3,"ok":false}"#)
                .unwrap()
                .1
                .unwrap_err(),
            "终端尺寸调整失败"
        );
    }

    #[test]
    fn drop_kills_child_process() {
        let terminal = fake_terminal();
        let pid = terminal.pid();
        assert!(process_alive(pid));
        drop(terminal);
        let deadline = Instant::now() + Duration::from_secs(5);
        while process_alive(pid) {
            assert!(Instant::now() < deadline, "Drop 后子进程仍存活：{pid}");
            thread::sleep(Duration::from_millis(50));
        }
    }
}
