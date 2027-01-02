use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
#[cfg(windows)]
use std::os::windows::{fs::MetadataExt, process::CommandExt};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

pub(crate) fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(unix)]
    {
        meta.is_symlink()
    }
}

/// How long the Linux `vela-wsl --job` supervisor may spend cleaning up
/// descendants after a termination signal before it reports failure
/// (linux.rs `CLEANUP_DEADLINE` aliases this). Single source of truth:
/// every caller that terminates a possible supervisor child must wait
/// longer than this before force-killing it, or the SIGKILL bypasses
/// cleanup mid-way and orphans the remaining descendants (issue #433).
pub(crate) const SUPERVISOR_CLEANUP_DEADLINE: Duration = Duration::from_secs(10);
/// Grace to wait after terminating a possible supervisor child before
/// force-killing it: the cleanup deadline above plus margin for the
/// supervisor to notice the signal, finish cleanup and exit. On Windows
/// terminate is already a kill, so the wait returns at once.
pub(crate) const SUPERVISOR_TERMINATE_GRACE: Duration =
    Duration::from_secs(SUPERVISOR_CLEANUP_DEADLINE.as_secs() + 5);

pub(crate) fn terminate(child: &mut std::process::Child) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        child.kill()
    }
    #[cfg(target_os = "linux")]
    {
        if child.try_wait()?.is_none()
            && unsafe { libc::kill(child.id() as i32, libc::SIGTERM) } != 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Wait up to `grace` for `child` to exit, returning its status if it was
/// reaped in time. Never waits unboundedly: a process stuck in
/// uninterruptible sleep (D state) must not hang the caller forever.
fn wait_bounded(child: &mut std::process::Child, grace: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + grace;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => return None,
        }
    }
}

/// How long to wait after force-killing a child that outlasted its
/// termination grace before giving up on reaping it. SIGKILL cannot be
/// caught, so only a process stuck in uninterruptible sleep can outlast
/// this; it does not need the full supervisor grace again (issue #514,
/// mirroring the split in jobs.rs for issue #433).
const FORCE_KILL_WAIT: Duration = Duration::from_secs(5);

/// Post-force-kill reap wait for a given termination `grace`: capped at
/// `FORCE_KILL_WAIT` so a supervisor-length grace does not double the
/// worst-case Drop/cancel block, and never longer than `grace` itself so
/// short-grace callers keep their bound.
fn force_kill_wait(grace: Duration) -> Duration {
    grace.min(FORCE_KILL_WAIT)
}

/// Terminate `child`, wait up to `grace` for it to exit, then force-kill
/// and wait up to `force_kill_wait(grace)` again. Returns whether the
/// child was reaped. Never waits unboundedly: a process ignoring SIGTERM
/// must not be able to hang stop/cancel (and, through `workspace_lock`,
/// every other workspace operation) forever. Callers terminating a
/// possible Linux supervisor child must pass `SUPERVISOR_TERMINATE_GRACE`
/// so the force-kill cannot land mid descendant-cleanup (issue #514).
pub(crate) fn terminate_and_wait(child: &mut std::process::Child, grace: Duration) -> bool {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return true;
    }
    let _ = terminate(child);
    if wait_bounded(child, grace).is_some() {
        return true;
    }
    let _ = child.kill();
    wait_bounded(child, force_kill_wait(grace)).is_some()
}

/// Bytes of stderr tail kept for failure reporting. The head buffer is
/// capped for return to callers, so a cleanup error printed at the very
/// end (the supervisor reporting descendants that would not die) would
/// fall past the cap and be lost; the tail is tracked separately
/// (issue #434).
const STDERR_TAIL_BYTES: usize = 4096;
/// Characters of stderr tail attached to a failure message.
const STDERR_TAIL_CHARS: usize = 1000;

/// Notes describing how termination of a failed child went: terminate /
/// force-kill errors and whether the child was actually reaped. Empty
/// when termination was clean, so the common timeout message stays
/// short. Pure so every combination is testable without a stuck process.
fn termination_notes(
    pid: u32,
    terminate_error: Option<&std::io::Error>,
    kill_error: Option<&std::io::Error>,
    reaped: bool,
) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(error) = terminate_error {
        notes.push(format!("终止子进程（pid {pid}）失败：{error}"));
    }
    if let Some(error) = kill_error {
        notes.push(format!("强杀子进程（pid {pid}）失败：{error}"));
    }
    if !reaped {
        notes.push(format!(
            "子进程（pid {pid}）在终止宽限与强杀后仍未回收，可能仍有后代进程在运行，请手动检查"
        ));
    }
    notes
}

/// Last `max_chars` characters of `bytes` as lossy text, prefixed with
/// an ellipsis when truncated. Used for the stderr tail attached to
/// failures; the supervisor's descendant-cleanup error (with residual
/// pids) is printed there just before it exits.
fn stderr_tail_text(bytes: &[u8], max_chars: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    let total = text.chars().count();
    if total <= max_chars {
        return text.into_owned();
    }
    let tail: String = text.chars().skip(total - max_chars).collect();
    format!("…{tail}")
}

/// Compose a `run_bounded` failure message: the base reason, any
/// termination notes, and the stderr tail. When the child was not
/// reaped the base wording must not claim it was terminated.
fn bounded_failure_message(
    failure: &str,
    notes: &[String],
    reaped: bool,
    stderr_tail: &str,
) -> String {
    let mut message = if reaped {
        failure.to_owned()
    } else {
        failure.replace("已终止", "已尝试终止")
    };
    for note in notes {
        message.push('；');
        message.push_str(note);
    }
    let tail = stderr_tail.replace('\r', "\n");
    let tail = tail.trim();
    if !tail.is_empty() {
        message.push_str("\n子进程 stderr 尾部：");
        message.push_str(tail);
    }
    message
}

pub(crate) struct BoundedOutput {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

/// Run `command` with a hard deadline and bounded captured output.
///
/// stdout beyond `stdout_cap` terminates the child and errors instead of
/// buffering without limit; stderr is truncated at `stderr_cap` and
/// drained (progress output must not block or OOM the caller). On timeout
/// or stdout overflow the child is first terminated (on Linux SIGTERM, so
/// a supervisor child can clean up its descendants instead of orphaning
/// them) and only force-killed if it still has not exited after a bounded
/// grace. Reader threads are only awaited for a short grace after exit,
/// so a descendant holding a pipe cannot hang the caller; output
/// collected by then is what is returned. A failure message carries how
/// termination went (terminate/kill errors, whether the child was
/// actually reaped) and the stderr tail, so a supervisor descendant-
/// cleanup failure is reported instead of a bare "已终止" (issue #434).
pub(crate) fn run_bounded(
    command: &mut Command,
    timeout: Duration,
    stdout_cap: usize,
    stderr_cap: usize,
) -> Result<BoundedOutput> {
    struct ReaderOutput {
        buffer: Arc<Mutex<Vec<u8>>>,
        overflow: Arc<AtomicBool>,
        done: Arc<AtomicBool>,
        tail: Arc<Mutex<Vec<u8>>>,
    }

    fn reader(mut pipe: impl Read + Send + 'static, cap: usize, tail_cap: usize) -> ReaderOutput {
        let buffer = Arc::new(Mutex::new(Vec::new()));
        let overflow = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let tail = Arc::new(Mutex::new(Vec::new()));
        let (sink, over, finished, tail_sink) =
            (buffer.clone(), overflow.clone(), done.clone(), tail.clone());
        std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if let Ok(mut kept) = sink.lock() {
                            let room = cap.saturating_sub(kept.len());
                            if read > room {
                                over.store(true, Ordering::Release);
                            }
                            kept.extend_from_slice(&chunk[..read.min(room)]);
                        }
                        if tail_cap > 0 {
                            if let Ok(mut kept) = tail_sink.lock() {
                                kept.extend_from_slice(&chunk[..read]);
                                if kept.len() > tail_cap {
                                    let excess = kept.len() - tail_cap;
                                    kept.drain(..excess);
                                }
                            }
                        }
                    }
                }
            }
            finished.store(true, Ordering::Release);
        });
        ReaderOutput {
            buffer,
            overflow,
            done,
            tail,
        }
    }

    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let ReaderOutput {
        buffer: stdout,
        overflow: stdout_overflow,
        done: stdout_done,
        tail: _stdout_tail,
    } = reader(child.stdout.take().expect("stdout piped"), stdout_cap, 0);
    let ReaderOutput {
        buffer: stderr,
        overflow: _stderr_overflow,
        done: stderr_done,
        tail: stderr_tail,
    } = reader(
        child.stderr.take().expect("stderr piped"),
        stderr_cap,
        STDERR_TAIL_BYTES,
    );
    let deadline = Instant::now() + timeout;
    let mut failure: Option<String> = None;
    let mut cleanup_notes: Vec<String> = Vec::new();
    let status = 'wait: loop {
        match child.try_wait()? {
            Some(status) => break Some(status),
            None => {
                if stdout_overflow.load(Ordering::Acquire) {
                    failure = Some(format!(
                        "输出超过上限（{} MiB），已终止",
                        stdout_cap / (1024 * 1024)
                    ));
                } else if Instant::now() >= deadline {
                    failure = Some(format!("执行超过 {} 秒未结束，已终止", timeout.as_secs()));
                }
                if failure.is_some() {
                    // Terminate before force-killing: on Linux the direct
                    // child is usually the `vela-wsl --job` supervisor, and
                    // SIGKILLing it would bypass its descendant cleanup,
                    // orphaning grandchildren (ssh, credential helpers)
                    // that keep running and hold our pipes. SIGTERM lets
                    // the supervisor run that cleanup, which may take up
                    // to `SUPERVISOR_CLEANUP_DEADLINE`, so allow
                    // `SUPERVISOR_TERMINATE_GRACE` before escalating.
                    // On Windows terminate is
                    // already a kill and the wait returns at once. The
                    // force-kill reap stays bounded at 5s so even a child
                    // stuck in D state cannot hang us. Terminate/kill
                    // errors and a still-unreaped child are recorded for
                    // the failure message instead of being discarded
                    // (issue #434).
                    let terminate_result = terminate(&mut child);
                    let (status, kill_result) =
                        match wait_bounded(&mut child, SUPERVISOR_TERMINATE_GRACE) {
                            Some(status) => (Some(status), None),
                            None => {
                                let kill_result = child.kill();
                                (
                                    wait_bounded(&mut child, Duration::from_secs(5)),
                                    Some(kill_result),
                                )
                            }
                        };
                    cleanup_notes = termination_notes(
                        child.id(),
                        terminate_result.as_ref().err(),
                        kill_result
                            .as_ref()
                            .and_then(|result| result.as_ref().err()),
                        status.is_some(),
                    );
                    break 'wait status;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    };
    // Give readers a short grace to drain what the child already wrote;
    // a descendant still holding a pipe must not block the caller.
    let drain_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < drain_deadline
        && !(stdout_done.load(Ordering::Acquire) && stderr_done.load(Ordering::Acquire))
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    let stderr_tail = stderr_tail
        .lock()
        .map(|kept| stderr_tail_text(&kept, STDERR_TAIL_CHARS))
        .unwrap_or_default();
    if let Some(failure) = failure {
        bail!(
            "{}",
            bounded_failure_message(&failure, &cleanup_notes, status.is_some(), &stderr_tail)
        );
    }
    let status = status.context("子进程状态未知")?;
    if stdout_overflow.load(Ordering::Acquire) {
        // The child exited on its own past the cap; a supervisor
        // cleanup failure it printed to stderr must not be lost either.
        bail!(
            "{}",
            bounded_failure_message(
                &format!("输出超过上限（{} MiB），已终止", stdout_cap / (1024 * 1024)),
                &[],
                true,
                &stderr_tail,
            )
        );
    }
    Ok(BoundedOutput {
        status,
        stdout: stdout.lock().map(|kept| kept.clone()).unwrap_or_default(),
        stderr: stderr.lock().map(|kept| kept.clone()).unwrap_or_default(),
    })
}

/// 单个配置文件（`.vela.yaml` / `.vela.local.yaml`）的大小上限。
/// 配置在信任预览阶段就会被读取，未信任仓库的大文件不得在预览时
/// 就耗尽资源（issue #141）；256 KiB 对声明式配置绰绰有余。
const MAX_CONFIG_BYTES: u64 = 256 * 1024;
/// 别名展开后的节点数上限：serde_yaml 0.9 没有展开预算，锚点嵌套
/// 别名（billion laughs）能把几 KiB 文件展开成无界内存，大小上限
/// 本身挡不住，必须在解析时按展开后的节点计数（issue #141）。
const MAX_CONFIG_NODES: usize = 50_000;
/// 别名展开后的标量总字节上限（与节点数上限一起封顶展开内存）。
const MAX_CONFIG_SCALAR_BYTES: usize = 4 * 1024 * 1024;
/// 嵌套深度上限：配置实际深度约 5 层；深嵌套（含别名自引用展开）
/// 会让递归反序列化栈溢出，必须在解析时拒绝。
const MAX_CONFIG_DEPTH: usize = 64;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    #[serde(skip)]
    pub(crate) hooks: BTreeMap<String, String>,
    /// 配置格式版本；缺失按版本 1 兼容旧配置，存在时只接受 1
    /// （逐文件校验见 `validate_config_mapping`，合并后在 `load`
    /// 再校验一次）。未知字段一律报错，拼写错误（如 `verfy:`）
    /// 不得静默忽略后按错误配置完成信任。
    version: Option<u64>,
    worktree: Worktree,
    isolation: Isolation,
    #[serde(rename = "mcpServers")]
    pub mcp_servers: Vec<String>,
    pub verify: BTreeMap<String, Vec<Step>>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Worktree {
    shared_directories: Vec<String>,
    copy_files: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Isolation {
    ports: BTreeMap<String, Port>,
    env: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Port {
    base: u16,
    stride: Option<u16>,
}

/// `timeoutSec` 的上限（秒）。0 会让步骤必然超时、超大值等于无超时，
/// 两者都是配置笔误，必须在配置加载期报错而不是运行时才暴露
/// （issue #167）。默认超时为 120s（verify）/ 300s（integration），
/// 本仓配置最大 900s，1 小时留有充足余量。
pub(crate) const MAX_STEP_TIMEOUT_SEC: u64 = 3600;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Step {
    pub name: String,
    pub run: String,
    pub cwd: Option<String>,
    pub timeout_sec: Option<u64>,
    #[serde(default)]
    pub when: Vec<String>,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub artifacts: Vec<String>,
}

/// 解析预算：按别名展开后的节点数、标量字节与嵌套深度计数。
/// serde_yaml 解析别名时重放锚点事件，所以展开量会逐节点经过
/// `BoundedValue` 的 Visitor，超限即中止解析，内存始终有界。
#[derive(Clone, Copy, Default)]
struct ParseBudget {
    nodes: usize,
    scalar_bytes: usize,
    depth: usize,
}

thread_local! {
    static CONFIG_PARSE_BUDGET: std::cell::Cell<Option<ParseBudget>> =
        const { std::cell::Cell::new(None) };
}

fn charge_config_node(scalar_bytes: usize) -> std::result::Result<(), String> {
    CONFIG_PARSE_BUDGET.with(|cell| {
        let Some(mut budget) = cell.get() else {
            return Ok(());
        };
        budget.nodes += 1;
        budget.scalar_bytes += scalar_bytes;
        cell.set(Some(budget));
        if budget.nodes > MAX_CONFIG_NODES || budget.scalar_bytes > MAX_CONFIG_SCALAR_BYTES {
            return Err(format!(
                "配置展开后过大（节点或标量超过上限：{MAX_CONFIG_NODES} 节点 / {} MiB 标量），已拒绝解析",
                MAX_CONFIG_SCALAR_BYTES / (1024 * 1024)
            ));
        }
        Ok(())
    })
}

struct ConfigDepthGuard;

impl ConfigDepthGuard {
    fn enter() -> std::result::Result<Self, String> {
        CONFIG_PARSE_BUDGET.with(|cell| {
            if let Some(mut budget) = cell.get() {
                budget.depth += 1;
                cell.set(Some(budget));
                if budget.depth > MAX_CONFIG_DEPTH {
                    return Err(format!("配置嵌套超过 {MAX_CONFIG_DEPTH} 层，已拒绝解析"));
                }
            }
            Ok(Self)
        })
    }
}

impl Drop for ConfigDepthGuard {
    fn drop(&mut self) {
        CONFIG_PARSE_BUDGET.with(|cell| {
            if let Some(mut budget) = cell.get() {
                budget.depth = budget.depth.saturating_sub(1);
                cell.set(Some(budget));
            }
        });
    }
}

/// 有界版 `serde_yaml::Value`：与原 Value 语义一致（标量类型、
/// 标签、锚点/别名均保留），但展开量受 `ParseBudget` 封顶，
/// 且同一映射内的重复键明确报错而非后写覆盖先写。
struct BoundedValue(serde_yaml::Value);

impl<'de> Deserialize<'de> for BoundedValue {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::{
            self, DeserializeSeed, EnumAccess, Error as _, MapAccess, SeqAccess, VariantAccess,
            Visitor,
        };

        struct BoundedVisitor;

        impl<'de> Visitor<'de> for BoundedVisitor {
            type Value = BoundedValue;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("any YAML value")
            }

            fn visit_bool<E>(self, value: bool) -> std::result::Result<BoundedValue, E>
            where
                E: de::Error,
            {
                charge_config_node(0).map_err(E::custom)?;
                Ok(BoundedValue(serde_yaml::Value::Bool(value)))
            }

            fn visit_i64<E>(self, value: i64) -> std::result::Result<BoundedValue, E>
            where
                E: de::Error,
            {
                charge_config_node(0).map_err(E::custom)?;
                Ok(BoundedValue(serde_yaml::Value::Number(value.into())))
            }

            fn visit_u64<E>(self, value: u64) -> std::result::Result<BoundedValue, E>
            where
                E: de::Error,
            {
                charge_config_node(0).map_err(E::custom)?;
                Ok(BoundedValue(serde_yaml::Value::Number(value.into())))
            }

            fn visit_f64<E>(self, value: f64) -> std::result::Result<BoundedValue, E>
            where
                E: de::Error,
            {
                charge_config_node(0).map_err(E::custom)?;
                Ok(BoundedValue(serde_yaml::Value::Number(value.into())))
            }

            fn visit_str<E>(self, value: &str) -> std::result::Result<BoundedValue, E>
            where
                E: de::Error,
            {
                charge_config_node(value.len()).map_err(E::custom)?;
                Ok(BoundedValue(serde_yaml::Value::String(value.to_owned())))
            }

            fn visit_string<E>(self, value: String) -> std::result::Result<BoundedValue, E>
            where
                E: de::Error,
            {
                charge_config_node(value.len()).map_err(E::custom)?;
                Ok(BoundedValue(serde_yaml::Value::String(value)))
            }

            fn visit_unit<E>(self) -> std::result::Result<BoundedValue, E>
            where
                E: de::Error,
            {
                charge_config_node(0).map_err(E::custom)?;
                Ok(BoundedValue(serde_yaml::Value::Null))
            }

            fn visit_none<E>(self) -> std::result::Result<BoundedValue, E>
            where
                E: de::Error,
            {
                charge_config_node(0).map_err(E::custom)?;
                Ok(BoundedValue(serde_yaml::Value::Null))
            }

            fn visit_some<D>(self, deserializer: D) -> std::result::Result<BoundedValue, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                BoundedValue::deserialize(deserializer)
            }

            fn visit_seq<A>(self, mut data: A) -> std::result::Result<BoundedValue, A::Error>
            where
                A: SeqAccess<'de>,
            {
                charge_config_node(0).map_err(A::Error::custom)?;
                let _depth = ConfigDepthGuard::enter().map_err(A::Error::custom)?;
                let mut sequence = serde_yaml::Sequence::new();
                while let Some(item) = data.next_element::<BoundedValue>()? {
                    sequence.push(item.0);
                }
                Ok(BoundedValue(serde_yaml::Value::Sequence(sequence)))
            }

            fn visit_map<A>(self, mut data: A) -> std::result::Result<BoundedValue, A::Error>
            where
                A: MapAccess<'de>,
            {
                charge_config_node(0).map_err(A::Error::custom)?;
                let _depth = ConfigDepthGuard::enter().map_err(A::Error::custom)?;
                let mut mapping = serde_yaml::Mapping::new();
                while let Some((key, value)) = data.next_entry::<BoundedValue, BoundedValue>()? {
                    match mapping.entry(key.0) {
                        serde_yaml::mapping::Entry::Occupied(_) => {
                            return Err(A::Error::custom(
                                "配置存在重复键，后写覆盖先写会静默丢失配置，已拒绝",
                            ));
                        }
                        serde_yaml::mapping::Entry::Vacant(entry) => {
                            entry.insert(value.0);
                        }
                    }
                }
                Ok(BoundedValue(serde_yaml::Value::Mapping(mapping)))
            }

            fn visit_enum<A>(self, data: A) -> std::result::Result<BoundedValue, A::Error>
            where
                A: EnumAccess<'de>,
            {
                struct TagVisitor;

                impl<'de> Visitor<'de> for TagVisitor {
                    type Value = String;

                    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                        formatter.write_str("YAML tag")
                    }

                    fn visit_str<E>(self, value: &str) -> std::result::Result<String, E>
                    where
                        E: de::Error,
                    {
                        self.visit_string(value.to_owned())
                    }

                    fn visit_string<E>(self, value: String) -> std::result::Result<String, E>
                    where
                        E: de::Error,
                    {
                        if value.is_empty() {
                            return Err(E::custom("empty YAML tag is not allowed"));
                        }
                        Ok(value)
                    }
                }

                struct TagSeed;

                impl<'de> DeserializeSeed<'de> for TagSeed {
                    type Value = String;

                    fn deserialize<D>(
                        self,
                        deserializer: D,
                    ) -> std::result::Result<String, D::Error>
                    where
                        D: serde::Deserializer<'de>,
                    {
                        deserializer.deserialize_string(TagVisitor)
                    }
                }

                let (tag, contents) = data.variant_seed(TagSeed)?;
                charge_config_node(tag.len()).map_err(A::Error::custom)?;
                let _depth = ConfigDepthGuard::enter().map_err(A::Error::custom)?;
                let value = contents.newtype_variant::<BoundedValue>()?;
                Ok(BoundedValue(serde_yaml::Value::Tagged(Box::new(
                    serde_yaml::value::TaggedValue {
                        tag: serde_yaml::value::Tag::new(tag),
                        value: value.0,
                    },
                ))))
            }
        }

        deserializer.deserialize_any(BoundedVisitor)
    }
}

fn parse_config_value(bytes: &[u8], name: &str) -> Result<serde_yaml::Value> {
    let previous = CONFIG_PARSE_BUDGET.with(|cell| cell.replace(Some(ParseBudget::default())));
    let parsed = serde_yaml::from_slice::<BoundedValue>(bytes);
    CONFIG_PARSE_BUDGET.with(|cell| cell.set(previous));
    parsed
        .map(|value| value.0)
        .map_err(|error| anyhow::anyhow!("{name} 解析失败：{error}"))
}

/// 逐文件校验顶层字段与版本：未知顶层字段（如拼写错误的 `verfy:`、
/// 不存在的 `hooks:`）与不支持的 `version` 必须明确报错，不能等
/// 合并后被 `.vela.local.yaml` 覆盖掩盖，也不能静默忽略。
fn validate_config_mapping(name: &str, mapping: &serde_yaml::Mapping) -> Result<()> {
    for (key, value) in mapping {
        let Some(key) = key.as_str() else {
            bail!("{name} 顶层键必须是字符串字段名");
        };
        match key {
            "version" => ensure!(
                value.as_u64() == Some(1),
                "{name} 的 version 不受支持（仅支持 version: 1；缺失时按版本 1 处理）"
            ),
            "worktree" | "isolation" | "mcpServers" | "verify" => {}
            other => bail!(
                "{name} 存在未知字段 `{other}`（支持的字段：version、worktree、isolation、mcpServers、verify）"
            ),
        }
    }
    // timeoutSec 逐文件校验：基础配置里的非法值即使被
    // .vela.local.yaml 覆盖同名 tier，也必须报错（与 version 同口径，
    // issue #167）。结构畸形（verify 不是映射等）不在此处理，合并后
    // 反序列化会明确报错；timeoutSec 为 null 按缺失处理。
    if let Some(tiers) = mapping
        .get("verify")
        .and_then(serde_yaml::Value::as_mapping)
    {
        for (tier, steps) in tiers {
            let Some(steps) = steps.as_sequence() else {
                continue;
            };
            for step in steps {
                let Some(timeout) = step.as_mapping().and_then(|step| step.get("timeoutSec"))
                else {
                    continue;
                };
                if timeout.is_null() {
                    continue;
                }
                ensure!(
                    timeout
                        .as_u64()
                        .is_some_and(|sec| (1..=MAX_STEP_TIMEOUT_SEC).contains(&sec)),
                    "{name} 的 verify.{} 步骤 timeoutSec 必须是 1–{MAX_STEP_TIMEOUT_SEC} 的整数秒",
                    tier.as_str().unwrap_or("?")
                );
            }
        }
    }
    Ok(())
}

fn merge(base: &mut serde_yaml::Value, next: serde_yaml::Value) {
    match (base, next) {
        (serde_yaml::Value::Mapping(map), serde_yaml::Value::Mapping(extra)) => {
            for (key, value) in extra {
                merge(map.entry(key).or_insert(serde_yaml::Value::Null), value);
            }
        }
        (base, value) => *base = value,
    }
}

pub fn load(root: &Path) -> Result<(Config, String)> {
    let mut hash = Sha256::new();
    let mut raw = serde_yaml::Value::Mapping(Default::default());
    for name in [".vela.yaml", ".vela.local.yaml"] {
        let path = root.join(name);
        if !path.try_exists()? {
            continue;
        }
        ensure!(!linked(&path.symlink_metadata()?), "配置不允许使用链接");
        // 有界读取：只读普通文件且不超过上限，读取本身封顶，
        // 大文件/FIFO/特殊文件在信任预览阶段即被拒绝（issue #141）。
        let bytes = crate::kernel::read_regular_bytes(
            root,
            &path,
            MAX_CONFIG_BYTES,
            &format!("{name} 超过 256 KiB 大小上限"),
        )?;
        hash.update(format!("{}:{name}{}:", name.len(), bytes.len()));
        hash.update(&bytes);
        match parse_config_value(&bytes, name)? {
            serde_yaml::Value::Null => {}
            serde_yaml::Value::Mapping(mapping) => {
                validate_config_mapping(name, &mapping)?;
                merge(&mut raw, serde_yaml::Value::Mapping(mapping));
            }
            _ => bail!("{name} 顶层必须是映射（字段键值对）"),
        }
    }
    let mut config: Config = serde_yaml::from_value(raw)?;
    ensure!(
        matches!(config.version, None | Some(1)),
        "配置 version 不受支持（仅支持 version: 1；缺失时按版本 1 处理）"
    );
    // 合并后再校验一次 timeoutSec（逐文件校验见
    // validate_config_mapping）：verify 与 integration 共用同一配置，
    // 0 必超时、超大等于无超时，都在配置期报错（issue #167）。
    for (tier, steps) in &config.verify {
        for step in steps {
            if let Some(sec) = step.timeout_sec {
                ensure!(
                    (1..=MAX_STEP_TIMEOUT_SEC).contains(&sec),
                    "verify.{tier} 步骤「{}」timeoutSec 必须是 1–{MAX_STEP_TIMEOUT_SEC} 的整数秒（当前 {sec}）",
                    step.name
                );
            }
        }
    }
    for event in ["PreTaskExec", "PostTaskExec"] {
        let relative = format!(".vela/hooks/{event}");
        let path = safe_path(root, &relative)?;
        if path.try_exists()? {
            // 与 .vela.yaml 同口径的有界普通文件读取（issue #442）：
            // safe_path 的链接检查与按路径 read_to_string 之间有
            // TOCTOU 窗口，并发写者可把钩子换成 FIFO（永久阻塞）、
            // 指向工作区外的链接（外部文件首行成为钩子命令）或
            // 大文件（8192 上限查的是换之前的 inode，读取无界）。
            // read_regular_bytes 逐级钉住句柄拒绝链接/非普通文件，
            // 读取本身封顶 8192 字节。
            let bytes = crate::kernel::read_regular_bytes(
                root,
                &path,
                8192,
                &format!("钩子必须是 8 KiB 以内的 UTF-8 命令：{relative}"),
            )?;
            let text = String::from_utf8(bytes)
                .with_context(|| format!("钩子必须是 8 KiB 以内的 UTF-8 命令：{relative}"))?;
            let command = text.trim();
            ensure!(
                !command.is_empty() && !command.contains(['\r', '\n', '\0']),
                "钩子只接受一行命令：{relative}"
            );
            hash.update(format!("{}:{relative}{}:", relative.len(), text.len()));
            hash.update(text.as_bytes());
            config.hooks.insert(event.into(), command.into());
        }
    }
    for key in config
        .isolation
        .ports
        .keys()
        .chain(config.isolation.env.keys())
    {
        let upper = key.to_ascii_uppercase();
        ensure!(
            !key.is_empty()
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                && !["VELA_", "CLAUDE_", "ANTHROPIC_", "GIT_", "NODE_"]
                    .iter()
                    .any(|prefix| upper.starts_with(prefix))
                && !matches!(
                    upper.as_str(),
                    "PATH" | "PATHEXT" | "COMSPEC" | "SYSTEMROOT" | "WINDIR" | "USERPROFILE"
                ),
            "不安全的环境变量：{key}"
        );
    }
    for path in &config.worktree.shared_directories {
        ensure!(
            !path
                .to_lowercase()
                .split(['/', '\\'])
                .any(|part| matches!(part, "target" | "build" | "dist" | "out" | "bin" | "obj")),
            "禁止共享构建产物：{path}"
        );
        // 共享目录以链接进入 Worktree，受保护/配置目录不得经此带入
        // （issue #123，与模型工具的受保护名单同一口径）。
        ensure!(
            !path
                .split(['/', '\\'])
                .any(crate::kernel::hidden_from_model),
            "禁止共享受保护目录：{path}"
        );
    }
    for path in &config.worktree.copy_files {
        // copyFiles 同样过受保护检查；唯一豁免是末段 `.env*`——把本地
        // 环境文件带进 Worktree 是该配置的既有用途（本仓 .vela.yaml 即
        // 复制 .env.local），且复制后仍被模型工具/Diff/Checkpoint 的
        // 受保护名单挡住。路径中间段出现受保护目录仍拒绝。
        let segments: Vec<&str> = path.split(['/', '\\']).collect();
        let blocked = segments.iter().enumerate().any(|(index, part)| {
            crate::kernel::hidden_from_model(part)
                && !(index + 1 == segments.len() && part.to_ascii_lowercase().starts_with(".env"))
        });
        ensure!(!blocked, "禁止复制受保护文件：{path}");
    }
    Ok((config, hex::encode(hash.finalize())))
}

pub fn safe_path(root: &Path, relative: &str) -> Result<PathBuf> {
    let mut path = root.to_owned();
    for part in relative.split(['/', '\\']) {
        ensure!(
            !part.is_empty()
                && !part.contains([':', '\0'])
                && !part.ends_with(['.', ' '])
                && !matches!(part.to_ascii_lowercase().as_str(), ".git" | ".ssh"),
            "路径越界或受保护：{relative}"
        );
        path.push(part);
        match path.symlink_metadata() {
            Ok(meta) => ensure!(!linked(&meta), "拒绝链接路径：{relative}"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(path)
}

pub type Ports = BTreeMap<String, u16>;

/// `Config::prepare` 跳过的一项声明（issue #168）：`kind` 是配置
/// 字段名（`copyFiles` / `sharedDirectories`），`path` 是声明的相对
/// 路径，`reason` 是 `source_missing` / `target_exists` /
/// `source_not_directory` 之一。
#[derive(Debug, PartialEq, Eq)]
pub struct PrepareSkip {
    pub kind: &'static str,
    pub path: String,
    pub reason: &'static str,
}

impl Config {
    pub fn allocate(&self, slot: u16, mut reserved: Vec<u16>) -> Result<Ports> {
        let mut ports = Ports::new();
        for (name, spec) in &self.isolation.ports {
            let stride = spec.stride.unwrap_or(10);
            ensure!(spec.base > 0 && stride > 0, "无效的端口配置");
            let port = (0..50u16)
                .filter_map(|index| {
                    spec.base
                        .checked_add(slot)?
                        .checked_add(index.checked_mul(stride)?)
                })
                .find(|port| {
                    !reserved.contains(port) && TcpListener::bind(("127.0.0.1", *port)).is_ok()
                })
                .context("没有可用端口")?;
            reserved.push(port);
            ports.insert(name.clone(), port);
        }
        Ok(ports)
    }

    pub fn environment(&self, task: &crate::Task) -> BTreeMap<String, String> {
        let mut values: BTreeMap<_, _> = task
            .ports
            .iter()
            .map(|(name, port)| (name.clone(), port.to_string()))
            .collect();
        values.insert("VELA_TASK_ID".into(), task.id.clone());
        if let Some(slot) = task.slot {
            values.insert("VELA_SLOT".into(), slot.to_string());
        }
        for (name, template) in &self.isolation.env {
            let mut text = template.clone();
            for (key, value) in &values {
                text = text.replace(&format!("${{{key}}}"), value);
            }
            values.insert(name.clone(), text);
        }
        values
    }

    /// 把声明的 `copyFiles` / `sharedDirectories` 带进新 Worktree，
    /// 返回被跳过的项（issue #168）。源不存在、目标已存在、共享源
    /// 不是目录都不再静默跳过：调用方把清单写进任务事件，用户能
    /// 看到声明的 .env/证书/共享目录为什么没到位。目标已存在仍
    /// 保留现有内容不覆盖，只报告。清单只带声明的相对路径与原因，
    /// 不带文件内容。
    pub fn prepare(&self, root: &Path, path: &Path) -> Result<Vec<PrepareSkip>> {
        let mut skipped = Vec::new();
        for name in &self.worktree.copy_files {
            let from = safe_path(root, name)?;
            let to = safe_path(path, name)?;
            if !from.try_exists()? {
                skipped.push(PrepareSkip {
                    kind: "copyFiles",
                    path: name.clone(),
                    reason: "source_missing",
                });
            } else if to.try_exists()? {
                skipped.push(PrepareSkip {
                    kind: "copyFiles",
                    path: name.clone(),
                    reason: "target_exists",
                });
            } else {
                ensure!(from.is_file(), "仅支持复制普通文件");
                fs::create_dir_all(to.parent().context("无效目标目录")?)?;
                fs::copy(from, to)?;
            }
        }
        for name in &self.worktree.shared_directories {
            let from = safe_path(root, name)?;
            let to = safe_path(path, name)?;
            if !from.try_exists()? {
                skipped.push(PrepareSkip {
                    kind: "sharedDirectories",
                    path: name.clone(),
                    reason: "source_missing",
                });
            } else if !from.is_dir() {
                skipped.push(PrepareSkip {
                    kind: "sharedDirectories",
                    path: name.clone(),
                    reason: "source_not_directory",
                });
            } else if to.try_exists()? {
                skipped.push(PrepareSkip {
                    kind: "sharedDirectories",
                    path: name.clone(),
                    reason: "target_exists",
                });
            } else {
                fs::create_dir_all(to.parent().context("无效共享目录")?)?;
                #[cfg(windows)]
                junction::create(from, to)?;
                #[cfg(unix)]
                std::os::unix::fs::symlink(from, to)?;
            }
        }
        Ok(skipped)
    }
}

pub(crate) fn binary(name: &str) -> Result<PathBuf> {
    if cfg!(test) {
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        return Ok(Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(profile)
            .join(name));
    }
    Ok(std::env::current_exe()?.with_file_name(name))
}

pub(crate) fn desktop() -> Result<PathBuf> {
    let names: &[&str] = if crate::IS_PREVIEW {
        &[
            "Vela-Preview.exe",
            "Vela.exe",
            "vela.exe",
            "vela-desktop.exe",
        ]
    } else {
        &[
            "Vela.exe",
            "vela.exe",
            "vela-desktop.exe",
            "Vela-Preview.exe",
        ]
    };
    for name in names {
        let path = binary(name)?;
        if path.is_file() {
            return Ok(path);
        }
    }
    bail!("missing desktop executable; build vela-desktop first")
}

#[cfg(windows)]
pub fn helper() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("VELA_NATIVE_HELPER") {
        return Ok(path.into());
    }
    let path = binary("vela-native.exe")?;
    if path.is_file() {
        return Ok(path);
    }
    if let Some(manifest) = std::env::var_os("CARGO_MANIFEST_DIR") {
        let fallback = PathBuf::from(manifest).join("../../target/debug/vela-native.exe");
        if fallback.is_file() {
            return Ok(fallback);
        }
    }
    bail!("缺少同目录的 vela-native.exe，禁止在没有 Job Object 时运行")
}

/// How much of the desktop/core environment a child process may inherit
/// (issue #274). The whitelist is tiered by child type instead of being
/// handed to every subprocess alike:
///
/// - `Restricted` (default): third-party ACP adapters, MCP servers, the
///   kernel model command and other untrusted children. No credential or
///   session handles and no toolchain homes.
/// - `Build`: user-configured verify/integration scripts, which must find
///   the same toolchains the user configured but still get no credential
///   or session handles.
/// - `Trusted`: Vela's own git/gh/glab invocations and the user's
///   terminal shell — the only children that legitimately need the
///   ssh-agent socket, the desktop display and the gh/glab/XDG config
///   locations.
///
/// Everything outside the tier's lists — API keys, tokens,
/// `GIT_SSH_COMMAND`, `GIT_CONFIG_*` and other execution-surface
/// variables that happen to sit in the parent environment — is dropped,
/// so no child receives desktop credentials by inheritance. Callers still
/// pass the variables a child legitimately needs explicitly via
/// `.env()`/`.envs()` (task environment, ACP/MCP profile values, `GIT_*`
/// values Vela sets itself); those are applied after the clear and keep
/// working. Auth that tools store on disk (git credential manager,
/// gh/glab config under HOME/APPDATA) is unaffected; only env-carried
/// tokens stop flowing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ChildEnvTier {
    Restricted,
    Build,
    Trusted,
}

/// Base variables every child may inherit, whatever its tier.
const CHILD_ENV_WHITELIST: &[&str] = &[
    // Executable lookup and OS basics.
    "PATH",
    "PATHEXT",
    "SystemRoot",
    "WINDIR",
    "COMSPEC",
    "OS",
    "PROCESSOR_ARCHITECTURE",
    "PROCESSOR_IDENTIFIER",
    "PROCESSOR_LEVEL",
    "PROCESSOR_REVISION",
    "NUMBER_OF_PROCESSORS",
    // Windows shell basics: cmd/PowerShell and .NET tools fail to start
    // without these path-like variables. The inherited `PSModulePath`
    // is deliberately not here (see the trusted list): it is an
    // execution surface — PowerShell auto-loads modules from it even
    // under `-NoProfile`. Restricted children instead get a synthesized
    // system-default value (see `sanitize_child_env_with_tier`),
    // because Windows PowerShell does not reconstruct one when the
    // variable is absent and core-module autoload (ConvertTo-Json,
    // Get-Location, …) then fails; Build/Trusted keep the inherited
    // value via the build list below and only fall back to the
    // synthesized default when the parent has none (issue #436).
    "SystemDrive",
    "ALLUSERSPROFILE",
    "PUBLIC",
    "DriverData",
    // Home/profile locations tools read their own config and stored
    // credentials from.
    "HOME",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "CommonProgramFiles(x86)",
    "CommonProgramW6432",
    // Cache/data locations only; `XDG_CONFIG_HOME` and the gh/glab
    // config dirs point at stored credentials and live in the trusted
    // list below.
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    // Boolean only: lets the user (and test fixtures) switch off the
    // system gitconfig. Unlike GIT_CONFIG_GLOBAL/SYSTEM it names no file
    // and cannot pick a command, so it is not an execution surface.
    "GIT_CONFIG_NOSYSTEM",
    // Identity and temp locations.
    "USERNAME",
    "USER",
    "LOGNAME",
    "USERDOMAIN",
    "COMPUTERNAME",
    "TEMP",
    "TMP",
    "TMPDIR",
    // Locale and terminal basics (LC_* is matched by prefix below).
    "LANG",
    "LANGUAGE",
    "TZ",
    "TERM",
    "SHELL",
    // Network egress configuration. Proxy variables may embed proxy
    // credentials, but they are the configuration subprocesses need to
    // reach the network at all; dropping them would break git/gh/adapter
    // traffic behind a proxy.
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
];

/// Toolchain homes for `Build` and `Trusted` children, so verify/build
/// steps and the terminal find the same toolchains the user configured.
/// Restricted children do not get them: e.g. `CARGO_HOME` holds registry
/// credentials and installed binaries, and tools fall back to their
/// HOME-relative defaults without it. `PSModulePath` is here too:
/// verify scripts are the user's own configured commands (frozen for
/// untrusted repositories) and legitimately use the user's PowerShell
/// modules; changing it also invalidates PowerShell's module-analysis
/// cache and stalls script startup. Restricted children instead get
/// the synthesized system-default value, and Build/Trusted children
/// fall back to it only when the parent environment has no usable
/// inherited value (issues #274/#436; see
/// `sanitize_child_env_with_tier`).
const CHILD_ENV_BUILD_WHITELIST: &[&str] = &[
    "PSModulePath",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "JAVA_HOME",
    "DOTNET_ROOT",
    "GOPATH",
];

/// Credential/session variables for `Trusted` children only (Vela's own
/// git/gh/glab calls and the user's terminal shell). `SSH_AUTH_SOCK` is
/// not an ordinary path: whoever holds it can ask ssh-agent to sign as
/// the user (git push, SSH login). `DISPLAY`/`WAYLAND_DISPLAY` expose
/// the desktop session (X11 screenshot/key injection); the one
/// restricted child that needs a display — the Playwright MCP preset —
/// is handed them explicitly in `mcp.rs`. `XDG_CONFIG_HOME`/
/// `GH_CONFIG_DIR`/`GLAB_CONFIG_DIR` locate stored gh/glab and other
/// tool credentials.
const CHILD_ENV_TRUSTED_WHITELIST: &[&str] = &[
    "XDG_CONFIG_HOME",
    "GH_CONFIG_DIR",
    "GLAB_CONFIG_DIR",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "SSH_AUTH_SOCK",
];

fn child_env_allowed(name: &str, tier: ChildEnvTier) -> bool {
    // Windows environment names are case-insensitive, and proxy variables
    // are conventionally lowercase on Unix; compare case-insensitively.
    let in_list = |list: &[&str]| {
        list.iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(name))
    };
    name.to_ascii_uppercase().starts_with("LC_")
        || in_list(CHILD_ENV_WHITELIST)
        || (tier != ChildEnvTier::Restricted && in_list(CHILD_ENV_BUILD_WHITELIST))
        || (tier == ChildEnvTier::Trusted && in_list(CHILD_ENV_TRUSTED_WHITELIST))
}

/// Clear the inherited environment of `command`, keeping only the
/// `Restricted` whitelist. Explicit `.env()` values set by the caller
/// before or after this call are preserved by `Command` semantics only
/// when set after the clear, so call this first and layer explicit
/// values on top.
pub(crate) fn sanitize_child_env(command: &mut Command) {
    sanitize_child_env_with_tier(command, ChildEnvTier::Restricted);
}

/// [`sanitize_child_env`] with an explicit [`ChildEnvTier`]; only call
/// sites that run Vela's own git/gh/glab or the user's terminal shell
/// may pass `Trusted`, and only verify/integration scripts `Build`.
pub(crate) fn sanitize_child_env_with_tier(command: &mut Command, tier: ChildEnvTier) {
    let kept: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os()
        .filter(|(name, _)| {
            name.to_str()
                .is_some_and(|name| child_env_allowed(name, tier))
        })
        .collect();
    command.env_clear();
    command.envs(kept);
    // Windows PowerShell does not reconstruct PSModulePath when it is
    // absent, so Restricted children get the synthesized system-default
    // module paths instead of the inherited value (which may name
    // user/custom directories — an auto-load execution surface).
    // Build/Trusted children keep the inherited value above when the
    // parent has one; when it is missing or empty (desktop launched
    // from a service/script without it) they get the same synthesized
    // default, or core-module autoload fails in verify scripts and
    // the terminal just as it did for Restricted children (#436).
    #[cfg(windows)]
    {
        let inherited = std::env::var_os("PSModulePath");
        if let Some(path) = ps_module_path_override(
            tier,
            inherited.as_deref(),
            std::env::var_os("ProgramFiles").as_deref(),
            std::env::var_os("SystemRoot").as_deref(),
        ) {
            command.env("PSModulePath", path);
        }
    }
}

/// The `PSModulePath` value to force on a child, if any: Restricted
/// children always get the synthesized system default (never the
/// inherited auto-load surface); Build/Trusted children keep a
/// non-empty inherited value untouched (changing it invalidates
/// PowerShell's module-analysis cache) and only fall back to the
/// synthesized default when the parent has none. `None` means leave
/// whatever the whitelist pass kept.
#[cfg(any(windows, test))]
fn ps_module_path_override(
    tier: ChildEnvTier,
    inherited: Option<&std::ffi::OsStr>,
    program_files: Option<&std::ffi::OsStr>,
    system_root: Option<&std::ffi::OsStr>,
) -> Option<std::ffi::OsString> {
    if tier != ChildEnvTier::Restricted && inherited.is_some_and(|value| !value.is_empty()) {
        return None;
    }
    default_ps_module_path(program_files, system_root)
}

/// Whether `dir` may anchor a synthesized module path: it must be
/// non-empty and absolute, so the result can never resolve against the
/// child's working directory (a model-writable worktree — issue #435).
/// Native absolute paths pass via [`Path::is_absolute`]; Windows forms
/// (drive-absolute `C:\…` / `C:/…` and UNC `\\server\share`) are also
/// recognized textually so tests can assert them on non-Windows CI,
/// where production never calls this. Empty, relative, root-relative
/// (`\Windows`) and drive-relative (`C:foo`, `C:`) values are rejected.
#[cfg(any(windows, test))]
fn is_absolute_install_root(dir: &std::ffi::OsStr) -> bool {
    if dir.is_empty() {
        return false;
    }
    if Path::new(dir).is_absolute() {
        return true;
    }
    let Some(dir) = dir.to_str() else {
        return false;
    };
    let bytes = dir.as_bytes();
    let is_sep = |byte: u8| byte == b'\\' || byte == b'/';
    // Drive-absolute: `C:\…` or `C:/…` (but not `C:` / `C:foo`).
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && is_sep(bytes[2]) {
        return true;
    }
    // UNC: `\\server\share…` with either separator; both the server and
    // the share component must be present and non-empty.
    if bytes.len() >= 2 && is_sep(bytes[0]) && is_sep(bytes[1]) {
        let rest = &dir[2..];
        if let Some(sep) = rest.find(['\\', '/']) {
            let (server, share) = rest.split_at(sep);
            let share = &share[1..];
            return !server.is_empty() && !share.is_empty() && !is_sep(share.as_bytes()[0]);
        }
    }
    false
}

/// The system-default Windows PowerShell module paths, built only from
/// the OS install locations — never the inherited `PSModulePath` and
/// never the per-user `Documents\WindowsPowerShell\Modules` directory.
/// A root that is missing, empty or not absolute contributes nothing
/// (issue #435), and an entry that cannot be represented in the joined
/// value (it contains a quote or the `;` separator) is dropped on its
/// own instead of silently discarding the whole synthesized value; the
/// remaining valid entries survive. Entries are joined with `;`
/// explicitly rather than `std::env::join_paths`: the value's format
/// is defined by Windows PowerShell, and the platform separator would
/// reject drive-letter entries (`C:\…` contains the Unix `:`) when
/// tests exercise Windows roots on Linux CI.
#[cfg(any(windows, test))]
fn default_ps_module_path(
    program_files: Option<&std::ffi::OsStr>,
    system_root: Option<&std::ffi::OsStr>,
) -> Option<std::ffi::OsString> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = program_files.filter(|dir| is_absolute_install_root(dir)) {
        candidates.push(Path::new(dir).join("WindowsPowerShell").join("Modules"));
    }
    if let Some(dir) = system_root.filter(|dir| is_absolute_install_root(dir)) {
        candidates.push(
            Path::new(dir)
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("Modules"),
        );
    }
    // A quote or `;` can never appear in a representable PSModulePath
    // entry (`;` is its separator); such an entry drops alone.
    let parts: Vec<PathBuf> = candidates
        .into_iter()
        .filter(|part| {
            !part
                .as_os_str()
                .as_encoded_bytes()
                .iter()
                .any(|byte| *byte == b'"' || *byte == b';')
        })
        .collect();
    if parts.is_empty() {
        return None;
    }
    let mut joined = std::ffi::OsString::new();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            joined.push(";");
        }
        joined.push(part);
    }
    Some(joined)
}

/// A job child with the default `Restricted` environment tier: safe for
/// third-party adapters, MCP servers and other untrusted children.
pub fn job(cwd: &Path, mode: &str) -> Result<Command> {
    job_with_tier(cwd, mode, ChildEnvTier::Restricted)
}

/// [`job`] with an explicit [`ChildEnvTier`] (see
/// [`sanitize_child_env_with_tier`] for who may claim which tier).
pub(crate) fn job_with_tier(cwd: &Path, mode: &str, tier: ChildEnvTier) -> Result<Command> {
    #[cfg(windows)]
    let mut child = Command::new(helper()?);
    #[cfg(windows)]
    child.creation_flags(0x08000000);
    #[cfg(target_os = "linux")]
    let mut child = {
        crate::linux::native_path(cwd)?;
        let mut command = Command::new(crate::linux::executable()?);
        command.arg("--job");
        command
    };
    sanitize_child_env_with_tier(&mut child, tier);
    if let Ok(vela_home) = crate::home() {
        child.env("VELA_HOME", vela_home);
    }
    child
        .arg(mode)
        .arg(std::process::id().to_string())
        .current_dir(cwd)
        .env("LANG", "C.UTF-8")
        .env("LC_ALL", "C.UTF-8")
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .env("FORCE_COLOR", "0");
    Ok(child)
}

pub fn job_exec(cwd: &Path, program: &Path, args: &[String]) -> Result<Command> {
    ensure!(program.is_absolute() && program.is_file(), "适配器路径无效");
    #[cfg(target_os = "linux")]
    crate::linux::native_path(program)?;
    #[cfg(windows)]
    {
        let extension = program
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if extension == "cmd" || extension == "bat" {
            let mut line = batch_arg(&program.to_string_lossy())?;
            for arg in args {
                line.push(' ');
                line.push_str(&batch_arg(arg)?);
            }
            let mut command = job(cwd, "shell")?;
            command.arg(line);
            return Ok(command);
        }
        if extension == "ps1" {
            let mut command = job(cwd, "run")?;
            command
            .arg(
                Path::new(&std::env::var_os("SystemRoot").context("缺少 SystemRoot")?)
                    .join("System32")
                    .join("WindowsPowerShell")
                    .join("v1.0")
                    .join("powershell.exe"),
            )
            .env("VELA_ADAPTER_SCRIPT", program)
            .env("VELA_ADAPTER_ARGS", serde_json::to_string(args)?)
            .args(["-NoProfile", "-NonInteractive", "-Command",
                "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=$OutputEncoding=[Text.UTF8Encoding]::new($false); $values=@(ConvertFrom-Json -InputObject $env:VELA_ADAPTER_ARGS); & $env:VELA_ADAPTER_SCRIPT @values; if ($LASTEXITCODE) { exit $LASTEXITCODE }"]);
            return Ok(command);
        }
    }
    let mut command = job(cwd, "run")?;
    command.arg(program).args(args);
    Ok(command)
}

#[cfg(windows)]
fn batch_arg(value: &str) -> Result<String> {
    ensure!(
        !value.contains(['\r', '\n', '"', '%', '!', '&', '|', '^', '<', '>', '(', ')']),
        "批处理参数包含不安全字符"
    );
    if value.is_empty() || value.contains([' ', '\t']) {
        Ok(format!("\"{value}\""))
    } else {
        Ok(value.to_owned())
    }
}

/// Temporary object directory: every object a command writes lands
/// there and is discarded with it. The real object directory is
/// exposed read-only through the temporary directory's
/// `info/alternates` file (not the `GIT_ALTERNATE_OBJECT_DIRECTORIES`
/// environment variable, whose `;`/`:` separator would split a
/// repository path containing that character, PR #423 review).
type ObjectDirs<'a> = Option<&'a Path>;

fn git_env(path: &Path, args: &[&str], index: Option<&Path>) -> Result<String> {
    git_impl(path, args, index, false, None)
}

fn git_env_objects(
    path: &Path,
    args: &[&str],
    index: Option<&Path>,
    objects: ObjectDirs<'_>,
) -> Result<String> {
    git_impl(path, args, index, false, objects)
}

/// Byte-returning variant for blob content: a committed copy in a
/// non-UTF-8 encoding (GBK/Latin-1 text with ASCII secret lines) must
/// still be comparable, so `cat-file -p` cannot go through the UTF-8
/// runner (PR #421 review).
fn git_env_bytes(path: &Path, args: &[&str], index: Option<&Path>) -> Result<Vec<u8>> {
    git_impl_bytes(path, args, index, false, None)
}

pub(crate) fn git_local_readonly(path: &Path, args: &[&str]) -> Result<String> {
    git_impl(path, args, None, true, None)
}

/// Neutralizing `-c` value for a repository-local config key that names a
/// command Git may run, or that can silently redirect the transport or
/// weaken TLS verification so the remote the user approved is not the one
/// Git contacts, or `None` when the key is neither surface. `-c` keys do
/// not support wildcards, so named drivers (filter/merge/diff) and
/// URL-scoped `http.<url>.*` keys must be enumerated from the local config
/// and overridden one by one (a generic `http.sslVerify=true` would lose
/// to a more specific local `http.<url>.sslVerify=false`).
/// Only local/worktree scope is neutralized: the user's global config (for
/// example a globally installed LFS filter or credential manager) is their
/// own trusted configuration and stays in effect.
fn executable_config_neutralizer(name: &str) -> Option<&'static str> {
    let name = name.to_ascii_lowercase();
    let exact = match name.as_str() {
        // Identity filter/diff text conversion; never the configured command.
        "core.pager" | "interactive.difffilter" => Some("cat"),
        // Fall back to the stock ssh; a repository must not pick the binary.
        "core.sshcommand" => Some("ssh"),
        // Empty resets the helper list / disables the proxy or askpass hook.
        "credential.helper"
        | "core.gitproxy"
        | "core.askpass"
        | "diff.external"
        | "core.alternaterefscommand"
        | "uploadpack.packobjectshook" => Some(""),
        // Editors must never open (or run) for Vela's non-interactive calls.
        "core.editor" | "sequence.editor" => Some("true"),
        _ => None,
    };
    if exact.is_some() {
        return exact;
    }
    let (section, rest) = name.split_once('.')?;
    let key = rest.rsplit('.').next()?;
    match (section, key) {
        // filter.<name>.clean/smudge/process/required: identity via cat.
        // A process filter speaking no protocol fails closed instead of
        // running the configured command.
        ("filter", _) => Some("cat"),
        // A merge driver that fails leaves a conflict instead of silently
        // producing a wrong merge or running the configured command.
        ("merge", "driver") => Some("false"),
        ("diff", "textconv") => Some("cat"),
        ("diff", "command") => Some(""),
        ("difftool", "cmd") | ("mergetool", "cmd") => Some("false"),
        ("credential", "helper") => Some(""),
        ("pager", _) => Some("cat"),
        ("gpg", "program") => Some("false"),
        ("submodule", "update") => Some("none"),
        ("tar", "command") => Some("false"),
        ("remote", "vcs") => Some(""),
        ("browser", "cmd") | ("man", "cmd") => Some("false"),
        // Transport/TLS surface (#249, #427, #518): a repository must
        // not turn off certificate verification, inject request headers
        // (an empty extraHeader value resets the list), route traffic
        // through its own proxy, read the user's cookie file (an empty
        // cookieFile reads nothing) or write response cookies back to
        // it, follow redirects past the initial request (`initial` is
        // Git's default), or pre-resolve the approved host name to an
        // address of its choosing (an empty curloptResolve value resets
        // the resolve list). `http.sslCAInfo`/`sslCAPath`, the
        // client-certificate pair `http.sslCert`/`sslKey`, the TLS
        // downgrade knobs `http.sslVersion`/`sslCipherList`, the TLS
        // backend/revocation knobs `http.sslBackend`/
        // `schannelCheckRevoke`/`schannelUseSSLCAInfo`, the proxy
        // client-certificate/trust keys `http.proxySSLCert`/
        // `proxySSLKey`/`proxySSLCAInfo`, `http.pinnedPubkey`, and the
        // `url.*.insteadOf` rewrites cannot be reset this way (an empty
        // CA or client-certificate path breaks TLS instead of restoring
        // the default, no `-c` value restores default TLS version/cipher
        // negotiation or the default backend/trust/revocation behavior,
        // and an empty insteadOf prefix matches every URL), so those are
        // refused outright in `local_refused_key` below.
        ("http", "sslverify") => Some("true"),
        ("http", "extraheader") | ("http", "proxy") | ("remote", "proxy") => Some(""),
        ("http", "cookiefile") => Some(""),
        ("http", "savecookies") => Some("false"),
        ("http", "followredirects") => Some("initial"),
        ("http", "curloptresolve") => Some(""),
        _ => None,
    }
}

fn is_local_include_key(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == "include.path" || (name.starts_with("includeif.") && name.ends_with(".path"))
}

/// Why a repository-local config key makes Vela refuse to run Git at all,
/// or `None` when the key may stay. These keys cannot be neutralized with
/// `-c`: an include is read before command-scope config; a
/// `url.<base>.insteadOf`/`pushInsteadOf` rewrite is applied by the
/// transport but not shown by `remote get-url`, so the approved push
/// target could differ from the contacted one, and no `-c` value resets
/// the rewrite list; a local `http.sslCAInfo`/`sslCAPath` replaces the
/// trust bundle and an empty override breaks TLS rather than restoring
/// the default; likewise a local `http.sslCert`/`sslKey` would present
/// the user's client certificate/private key to whatever server the
/// repository points at (an empty certificate path breaks TLS instead
/// of disabling client authentication), and a local
/// `http.sslVersion`/`sslCipherList` can downgrade TLS negotiation with
/// no `-c` value that restores the default negotiation. The same holds
/// for the remaining transport keys (#518): a local `http.sslBackend`
/// (for example `schannel`) swaps the trust store,
/// `http.schannelCheckRevoke=false` disables revocation checking and
/// `http.schannelUseSSLCAInfo` changes where the CA bundle comes from;
/// `http.proxySSLCert`/`proxySSLKey`/`proxySSLCAInfo` present a client
/// certificate to, or replace the trust bundle for, an HTTPS proxy
/// (which can still come from the whitelisted `HTTPS_PROXY` environment
/// even though a local `http.proxy` is neutralized); and
/// `http.pinnedPubkey` pins the server key, possibly from a local file.
/// The `sslCertPasswordProtected`/`proxySSLCertPasswordProtected`
/// companions only make sense next to those refused certificate keys,
/// so they are refused with them. The user's own such settings belong
/// in global config, which stays trusted and in effect.
fn local_refused_key(name: &str) -> Option<&'static str> {
    if is_local_include_key(name) {
        return Some("include");
    }
    let name = name.to_ascii_lowercase();
    let (section, rest) = name.split_once('.')?;
    let key = rest.rsplit('.').next()?;
    match (section, key) {
        ("url", "insteadof" | "pushinsteadof") => Some("url.insteadOf/pushInsteadOf"),
        ("http", "sslcainfo" | "sslcapath") => Some("http.sslCAInfo/sslCAPath"),
        ("http", "sslcert" | "sslkey") => Some("http.sslCert/sslKey"),
        ("http", "sslversion" | "sslcipherlist") => Some("http.sslVersion/sslCipherList"),
        ("http", "sslbackend") => Some("http.sslBackend"),
        ("http", "schannelcheckrevoke") => Some("http.schannelCheckRevoke"),
        ("http", "schannelusesslcainfo") => Some("http.schannelUseSSLCAInfo"),
        ("http", "proxysslcert" | "proxysslkey") => Some("http.proxySSLCert/proxySSLKey"),
        ("http", "proxysslcainfo") => Some("http.proxySSLCAInfo"),
        ("http", "pinnedpubkey") => Some("http.pinnedPubkey"),
        ("http", "sslcertpasswordprotected") => Some("http.sslCertPasswordProtected"),
        ("http", "proxysslcertpasswordprotected") => Some("http.proxySSLCertPasswordProtected"),
        _ => None,
    }
}

/// `-c` overrides neutralizing every executable or transport/TLS key in
/// the repository-local (and per-worktree) config. Listing config names
/// runs no configured command. Keys that cannot be undone with `-c`
/// (includes, URL rewrites, a replacement CA bundle, a client or proxy
/// certificate/key, TLS version/cipher downgrades, TLS backend/
/// revocation switches, a pinned public key; see `local_refused_key`)
/// are refused outright, so approval text built from `remote get-url`
/// cannot diverge from where a push actually goes.
fn local_config_neutralizers(path: &Path) -> Result<Vec<String>> {
    let mut scopes = vec!["--local"];
    let local_names = git_raw(
        path,
        &["config", "--local", "--null", "--name-only", "--list"],
        None,
        true,
        &[],
    )?;
    if local_names
        .split_terminator('\0')
        .any(|name| name.eq_ignore_ascii_case("extensions.worktreeconfig"))
    {
        // `--bool` so a bare `worktreeConfig` key (no `= value`) reads as
        // true, matching Git; a plain `--get` returns "" for it and would
        // skip the worktree scope. An explicit empty value reads as false,
        // and an invalid value errors out (fail closed).
        let value = git_raw(
            path,
            &[
                "config",
                "--local",
                "--bool",
                "--get",
                "extensions.worktreeconfig",
            ],
            None,
            true,
            &[],
        )?;
        if value.trim() == "true" {
            scopes.push("--worktree");
        }
    }
    let mut overrides = Vec::new();
    for scope in scopes {
        let names = if scope == "--local" {
            local_names.clone()
        } else if worktree_config_exists(path)? {
            git_raw(
                path,
                &["config", scope, "--null", "--name-only", "--list"],
                None,
                true,
                &[],
            )?
        } else {
            // extensions.worktreeConfig is on but this worktree has
            // no config.worktree yet (the usual case for the main
            // worktree): `git config --worktree --list` is fatal
            // ("unable to read config file") instead of empty, and
            // there are no per-worktree keys to neutralize or
            // refuse (issue #426).
            String::new()
        };
        for name in names.split_terminator('\0') {
            if let Some(kind) = local_refused_key(name) {
                bail!(
                    "仓库本地 Git 配置包含 {kind}（{name}），Vela 已拒绝运行 Git，以免仓库配置在审批前执行命令、把 Push 重写到审批未显示的远端、替换 TLS 信任根、关闭证书吊销检查、降级 TLS 或冒用客户端/代理证书；请移除该配置，或把你自己的配置移到全局 Git 配置后重试"
                );
            }
            if let Some(value) = executable_config_neutralizer(name) {
                overrides.push(format!("{name}={value}"));
            }
        }
    }
    overrides.sort();
    overrides.dedup();
    Ok(overrides)
}

/// Whether this worktree has a `config.worktree` file at all. Only
/// consulted when extensions.worktreeConfig is enabled; see
/// `local_config_neutralizers`.
fn worktree_config_exists(path: &Path) -> Result<bool> {
    let file = git_raw(
        path,
        &["rev-parse", "--git-path", "config.worktree"],
        None,
        true,
        &[],
    )?;
    Ok(path.join(file.trim()).try_exists()?)
}

fn git_impl(
    path: &Path,
    args: &[&str],
    index: Option<&Path>,
    readonly: bool,
    objects: ObjectDirs<'_>,
) -> Result<String> {
    Ok(
        String::from_utf8(git_impl_bytes(path, args, index, readonly, objects)?)?
            .trim_end_matches(['\n', '\r'])
            .to_string(),
    )
}

fn git_impl_bytes(
    path: &Path,
    args: &[&str],
    index: Option<&Path>,
    readonly: bool,
    objects: ObjectDirs<'_>,
) -> Result<Vec<u8>> {
    git_raw_bytes(
        path,
        args,
        index,
        readonly,
        &git_neutralizers(path, args)?,
        objects,
    )
}

/// `config` only reads/writes config values and `init` may run before a
/// repository exists; neither executes configured commands. Every other
/// command first neutralizes the repository-local execution surface so
/// status/add/checkout/rebase/push cannot run repository commands
/// before the user approves anything.
fn git_neutralizers(path: &Path, args: &[&str]) -> Result<Vec<String>> {
    if matches!(args.first(), Some(&"config" | &"init")) {
        Ok(Vec::new())
    } else {
        local_config_neutralizers(path)
    }
}

fn git_raw(
    path: &Path,
    args: &[&str],
    index: Option<&Path>,
    readonly: bool,
    neutralizers: &[String],
) -> Result<String> {
    Ok(String::from_utf8(git_raw_bytes(
        path,
        args,
        index,
        readonly,
        neutralizers,
        None,
    )?)?
    .trim_end_matches(['\n', '\r'])
    .to_string())
}

fn git_command(
    path: &Path,
    args: &[&str],
    index: Option<&Path>,
    readonly: bool,
    neutralizers: &[String],
    objects: ObjectDirs<'_>,
) -> Result<Command> {
    // Vela's own git: Trusted so SSH remotes can reach ssh-agent and
    // credential helpers find their config; the execution-surface
    // variables below are still removed explicitly.
    let mut child = job_with_tier(path, "run", ChildEnvTier::Trusted)?;
    // job() already cleared the inherited environment; remove these again
    // explicitly so the git execution surface stays closed even if the
    // whitelist grows: no inherited GIT_SSH_COMMAND/GIT_ASKPASS/
    // GIT_CONFIG_*/GIT_EXTERNAL_DIFF may pick commands git runs.
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_SSH_COMMAND",
        "GIT_SSH",
        "GIT_ASKPASS",
        "GIT_EXTERNAL_DIFF",
        "GIT_PAGER",
        "GIT_EDITOR",
        "GIT_SEQUENCE_EDITOR",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "GIT_TEMPLATE_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CEILING_DIRECTORIES",
        "GIT_DISCOVERY_ACROSS_FILESYSTEM",
        "GIT_TRACE",
        "GIT_TRACE_PACKET",
        "GIT_TRACE_CURL",
        // Inherited TLS weakening must not bypass the local-config
        // neutralization above (#249).
        "GIT_SSL_NO_VERIFY",
        "GIT_SSL_CAINFO",
        "GIT_SSL_CAPATH",
    ] {
        child.env_remove(key);
    }
    child
        .args([
            "git",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotePath=false",
            "-c",
            "color.ui=false",
            "-c",
            "protocol.ext.allow=never",
            // Vela's own commits are never signed by a configured program,
            // signatures are never verified through one, and operations
            // never recurse into submodules (whose own local config would
            // otherwise become an execution surface).
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgsign=false",
            "-c",
            "log.showSignature=false",
            "-c",
            "submodule.recurse=false",
            "-c",
            "status.submoduleSummary=false",
        ])
        .env("GIT_TERMINAL_PROMPT", "0");
    for neutralizer in neutralizers {
        child.args(["-c", neutralizer]);
    }
    child.args(args);
    if readonly {
        child
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "");
    }
    if let Some(index) = index {
        child
            .env("GIT_INDEX_FILE", index)
            .env("GIT_AUTHOR_NAME", "Vela")
            .env("GIT_AUTHOR_EMAIL", "vela@localhost")
            .env("GIT_COMMITTER_NAME", "Vela")
            .env("GIT_COMMITTER_EMAIL", "vela@localhost");
    }
    if let Some(temp_objects) = objects {
        child.env("GIT_OBJECT_DIRECTORY", temp_objects);
    }
    Ok(child)
}

/// Bounded run: a hung git (network push, credential helper) or an
/// unbounded diff must not hold `workspace_lock` — and thereby starve
/// stop — forever, nor buffer output without limit. Network
/// subcommands get a longer deadline than local ones.
fn git_bounded(command: &mut Command, args: &[&str]) -> Result<BoundedOutput> {
    let timeout = if matches!(
        args.first(),
        Some(&"push" | &"fetch" | &"pull" | &"clone" | &"ls-remote")
    ) {
        Duration::from_secs(600)
    } else {
        Duration::from_secs(180)
    };
    run_bounded(command, timeout, 64 * 1024 * 1024, 1024 * 1024)
        .map_err(|error| anyhow::anyhow!("Git {}：{error:#}", args[0]))
}

fn git_raw_bytes(
    path: &Path,
    args: &[&str],
    index: Option<&Path>,
    readonly: bool,
    neutralizers: &[String],
    objects: ObjectDirs<'_>,
) -> Result<Vec<u8>> {
    let mut child = git_command(path, args, index, readonly, neutralizers, objects)?;
    let output = git_bounded(&mut child, args)?;
    if !output.status.success() {
        bail!(
            "Git {}：{}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output.stdout)
}

/// Variant for Git commands whose non-zero exit carries meaningful stdout
/// (e.g. `merge-tree --write-tree --name-only` exits 1 and prints conflicted
/// paths). Uses the same command construction, config neutralizers and bounded
/// run as `git`, but lets the caller inspect the exit status; timeouts and
/// output overflow remain loud errors.
pub(crate) fn git_raw_output(path: &Path, args: &[&str]) -> Result<std::process::Output> {
    let neutralizers = git_neutralizers(path, args)?;
    let mut child = git_command(path, args, None, false, &neutralizers, None)?;
    let output = git_bounded(&mut child, args)?;
    Ok(std::process::Output {
        status: output.status,
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

pub fn git(path: &Path, args: &[&str]) -> Result<String> {
    git_env(path, args, None)
}

fn local_branches(path: &Path) -> Result<Vec<(String, String)>> {
    let refs = git(
        path,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(objectname)%09%(symref)",
            "refs/heads/",
        ],
    )?;
    Ok(refs
        .lines()
        .filter_map(|entry| {
            let mut fields = entry.split('\t');
            let (name, oid, symref) = (fields.next()?, fields.next()?, fields.next()?);
            if !symref.is_empty() || !name.starts_with("refs/heads/") {
                return None;
            }
            Some((name.to_owned(), oid.to_owned()))
        })
        .collect())
}

pub(crate) fn local_branch_refs(path: &Path) -> Result<Vec<String>> {
    Ok(local_branches(path)?
        .into_iter()
        .map(|(name, _)| name)
        .collect())
}

pub(crate) fn worktree_base(path: &Path, managed: bool, branch: Option<&str>) -> Result<String> {
    let revision = if let Some(reference) = branch {
        ensure!(managed, "只有隔离工作树可以选择基准分支");
        let (_, oid) = local_branches(path)?
            .into_iter()
            .find(|(name, _)| name == reference)
            .context("基准分支不存在或不是本地分支，请重新选择")?;
        format!("{oid}^{{commit}}")
    } else {
        "HEAD^{commit}".into()
    };
    git(
        path,
        &["rev-parse", "--verify", "--end-of-options", &revision],
    )
}

fn index_directory(path: &Path) -> Result<tempfile::TempDir> {
    let dir = git(path, &["rev-parse", "--absolute-git-dir"])?;
    Ok(tempfile::Builder::new()
        .prefix("vela-index-")
        .tempdir_in(dir)?)
}

fn worktree_path_key(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_owned()
    }
}

fn would_replace_ignored(path: &str, restored_paths: &BTreeSet<String>) -> bool {
    let key = worktree_path_key(path);
    if restored_paths.contains(&key)
        || key
            .match_indices('/')
            .any(|(boundary, _)| restored_paths.contains(&key[..boundary]))
    {
        return true;
    }
    let prefix = format!("{key}/");
    restored_paths
        .range(prefix.clone()..)
        .next()
        .is_some_and(|candidate| candidate.starts_with(&prefix))
}

/// Any path segment on the credential denylist (issue #120).
fn protected_path(path: &str) -> bool {
    path.split('/').any(crate::kernel::protected)
}

/// Protected paths plus repository config/hooks the model must not read
/// (issues #107/#120); used for model-facing diffs.
fn hidden_path(path: &str) -> bool {
    path.split('/').any(crate::kernel::hidden_from_model)
}

/// Base pathspecs approximating the protected/hidden segment names so
/// git itself filters the (potentially huge) ignored tree down to
/// possible secret sources; every hit is re-checked with the exact
/// predicate. The `.git` segment is deliberately absent: repository
/// internals are not worktree content a copy could be compared against.
/// Only the file form of each name is listed here; the directory-segment
/// form is derived for every entry (see `protected_source_pathspecs`).
const PROTECTED_SOURCE_PATHSPEC_BASES: &[&str] = &[
    ":(glob,icase)**/.env*",
    ":(glob,icase)**/*.key",
    ":(glob,icase)**/*.key.*",
    ":(glob,icase)**/*.key~",
    ":(glob,icase)**/*.key:*",
    ":(glob,icase)**/*.pem",
    ":(glob,icase)**/*.pem.*",
    ":(glob,icase)**/*.pem~",
    ":(glob,icase)**/*.pem:*",
    ":(glob,icase)**/*.pfx",
    ":(glob,icase)**/*.pfx.*",
    ":(glob,icase)**/*.pfx~",
    ":(glob,icase)**/*.pfx:*",
    ":(glob,icase)**/*.p12",
    ":(glob,icase)**/*.p12.*",
    ":(glob,icase)**/*.p12~",
    ":(glob,icase)**/*.p12:*",
    ":(glob,icase)**/*.keystore",
    ":(glob,icase)**/*.keystore.*",
    ":(glob,icase)**/*.keystore~",
    ":(glob,icase)**/*.keystore:*",
    ":(glob,icase)**/credential*",
    ":(glob,icase)**/credentials*",
    ":(glob,icase)**/id_rsa*",
    ":(glob,icase)**/id_ed25519*",
    ":(glob,icase)**/id_ecdsa*",
    ":(glob,icase)**/id_dsa*",
    ":(glob,icase)**/auth.json*",
    ":(glob,icase)**/.npmrc*",
    ":(glob,icase)**/.netrc*",
    ":(glob,icase)**/.git-credentials*",
    ":(glob,icase)**/.pypirc*",
    ":(glob,icase)**/.pgpass*",
    ":(glob,icase)**/.vela*",
    // Directory names with backup suffixes (`.ssh.bak/config`) strip to
    // the protected directory in the exact predicate, so the glob must
    // allow a suffix on the directory segment itself.
    ":(glob,icase)**/.ssh*",
    ":(glob,icase)**/.aws*",
    ":(glob,icase)**/.codex*",
    ":(glob,icase)**/.kube*",
    ":(glob,icase)**/.gnupg*",
    ":(glob,icase)**/.docker*",
    ":(glob,icase)**/.azure*",
    ":(glob,icase)**/.claude*",
    // Standard credential names/extensions (issue #291); the exact
    // predicate re-checks every hit, so `*` suffix over-approximation
    // here only costs enumeration, never a false fingerprint.
    ":(glob,icase)**/*.env*",
    ":(glob,icase)**/*.ppk*",
    ":(glob,icase)**/*.jks*",
    ":(glob,icase)**/*.keytab*",
    ":(glob,icase)**/*.kdbx*",
    ":(glob,icase)**/*.tfstate*",
    ":(glob,icase)**/*.tfvars*",
    ":(glob,icase)**/application_default_credentials*",
    ":(glob,icase)**/service-account*",
    ":(glob,icase)**/service_account*",
    ":(glob,icase)**/kubeconfig*",
    ":(glob,icase)**/.kubeconfig*",
    ":(glob,icase)**/secrets.yaml*",
    ":(glob,icase)**/secrets.yml*",
    ":(glob,icase)**/.secrets*",
    // Editor/OS copy variants (issue #291): Emacs autosave/lock,
    // `copy of ` and space copies, Vim swap files, and the leading
    // dot swap form of stem/exact names (`.credentials.json.swp`).
    // Suffix variants of exact names (`auth.json.bak1`, `.rej`,
    // `-2024`, ` (1)`) are already covered by the `name*` forms
    // above; extension files need the date/space suffix forms.
    ":(glob,icase)**/#*#*",
    ":(glob,icase)**/.#*",
    ":(glob,icase)**/copy of *",
    ":(glob,icase)**/* copy*",
    // Chinese Windows Explorer copy names (issue #445), same
    // over-approximation as `* copy*` above.
    ":(glob,icase)**/* 副本*",
    ":(glob,icase)**/* (*)*",
    // Vim swap numbering (`.swp`/`.swo`/`.swn`/...): `?` is the
    // wildmatch single-character wildcard in git glob pathspecs;
    // the explicit `.swp`/`.swo` forms stay as belt and braces.
    ":(glob,icase)**/*.swp*",
    ":(glob,icase)**/*.swo*",
    ":(glob,icase)**/*.sw?*",
    ":(glob,icase)**/.credential*",
    ":(glob,icase)**/.id_*",
    ":(glob,icase)**/.auth.json*",
    // Leading-dot forms (PR #432 review): the exact predicate strips
    // leading dots unconditionally (`..npmrc`, `..vela.yaml`,
    // `..ssh/config`, `.service-account.json`), so the pre-filter
    // needs the one-extra-dot form of dot names and the dotted form
    // of plain names.
    ":(glob,icase)**/..env*",
    ":(glob,icase)**/..npmrc*",
    ":(glob,icase)**/..netrc*",
    ":(glob,icase)**/..git-credentials*",
    ":(glob,icase)**/..pypirc*",
    ":(glob,icase)**/..pgpass*",
    ":(glob,icase)**/..vela*",
    ":(glob,icase)**/..ssh*",
    ":(glob,icase)**/..aws*",
    ":(glob,icase)**/..codex*",
    ":(glob,icase)**/..kube*",
    ":(glob,icase)**/..gnupg*",
    ":(glob,icase)**/..docker*",
    ":(glob,icase)**/..azure*",
    ":(glob,icase)**/..claude*",
    ":(glob,icase)**/..secrets*",
    ":(glob,icase)**/..credential*",
    ":(glob,icase)**/..id_*",
    ":(glob,icase)**/..auth.json*",
    ":(glob,icase)**/.application_default_credentials*",
    ":(glob,icase)**/..application_default_credentials*",
    ":(glob,icase)**/.service-account*",
    ":(glob,icase)**/..service-account*",
    ":(glob,icase)**/.service_account*",
    ":(glob,icase)**/..service_account*",
    ":(glob,icase)**/*.key-*",
    ":(glob,icase)**/*.key_*",
    ":(glob,icase)**/*.key *",
    ":(glob,icase)**/*.pem-*",
    ":(glob,icase)**/*.pem_*",
    ":(glob,icase)**/*.pem *",
    ":(glob,icase)**/*.pfx-*",
    ":(glob,icase)**/*.pfx_*",
    ":(glob,icase)**/*.pfx *",
    ":(glob,icase)**/*.p12-*",
    ":(glob,icase)**/*.p12_*",
    ":(glob,icase)**/*.p12 *",
    ":(glob,icase)**/*.keystore-*",
    ":(glob,icase)**/*.keystore_*",
    ":(glob,icase)**/*.keystore *",
    // Any number of leading dots (PR #432 review, fifth round):
    // the exact predicate strips them unconditionally, so
    // `...npmrc`/`...ssh/config` must enumerate; `..*` covers
    // every count >= 2 in one pattern instead of enumerating dot
    // counts, and a single dot before a copy prefix
    // (`.copy of auth.json`) needs its own forms. The exact
    // predicate re-checks every hit, so this only costs
    // enumeration of dot-prefixed names.
    ":(glob,icase)**/..*",
    ":(glob,icase)**/.copy of *",
    ":(glob,icase)**/.copy (*) of *",
];

/// Every base pathspec plus its `/**` directory-segment form. The exact
/// predicate matches any path segment, so a secret source can also sit
/// under a directory named like a credential file (`prod.env/x.txt`,
/// `service-account.json/x.txt`); git glob `*` does not cross `/`, so
/// the file form alone never enumerates those (issue #441). Deriving
/// both forms from the one base list keeps a future entry from being
/// added in file form only. Over-approximation only costs enumeration:
/// every hit is re-checked with the exact predicate.
fn protected_source_pathspecs() -> Vec<String> {
    PROTECTED_SOURCE_PATHSPEC_BASES
        .iter()
        .flat_map(|base| [(*base).to_owned(), format!("{base}/**")])
        .collect()
}

/// Bounds for copy detection (issue #270): at most this many secret
/// sources are fingerprinted and their significant lines are capped in
/// total. Exceeding either bound fails closed with a loud error naming
/// the excess instead of silently leaving sources unfingerprinted
/// (PR #421 review). File size is not a bound: sources and candidates
/// are scanned as a stream, so padding a copy past a size limit no
/// longer evades the line-overlap check.
const COPY_SOURCE_LIMIT: usize = 512;
const COPY_SOURCE_LINE_LIMIT: usize = 100_000;
/// Total bytes of stored significant lines across fingerprinted
/// sources; exceeding it fails closed like the line-count bound, so
/// many near-limit lines cannot grow memory without bound either.
const COPY_SOURCE_LINE_BYTES_LIMIT: usize = 64 * 1024 * 1024;
/// A single line longer than this is compared by a streaming hash
/// token instead of being buffered whole (PR #421 review): memory
/// stays bounded and a copied over-long credential line (long JWT,
/// one-line certificate) still matches its source.
const COPY_LINE_LIMIT: usize = 256 * 1024;
/// Base-side blobs larger than this are flagged without reading them:
/// the git runner buffers output, and failing closed beats leaking a
/// deleted secret line from a huge committed copy.
const COPY_BASE_BLOB_LIMIT: u64 = 16 * 1024 * 1024;

/// Strip a trailing comment (` # …`, ` // …`, ` ; …`, ` -- …`,
/// ` /* …`, ` */`) that starts outside quotes, returning the line
/// without it. The marker needs whitespace before it, so a value
/// containing `#`/`//` directly (`abc#def`, a URL) is not cut, and a
/// quoted value containing ` # ` keeps its full form only.
fn strip_trailing_comment(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut quote: Option<u8> = None;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        match quote {
            Some(open) => {
                if byte == b'\\' && open == b'"' {
                    index += 1;
                } else if byte == open {
                    quote = None;
                }
            }
            None => match byte {
                b'"' => quote = Some(byte),
                // An apostrophe inside a word (`don't`) does not open
                // a quoted segment; one after a separator does.
                b'\''
                    if index == 0
                        || matches!(bytes[index - 1], b'=' | b':' | b' ' | b'\t' | b'(' | b',') =>
                {
                    quote = Some(byte);
                }
                b' ' | b'\t' => {
                    // Evaluate the marker once per whitespace run and
                    // skip the whole run: re-scanning the remaining
                    // blanks at every position is quadratic on a
                    // long run (PR #509 review).
                    let rest = line[index..].trim_start_matches([' ', '\t']);
                    if rest.starts_with('#')
                        || rest.starts_with("//")
                        || rest.starts_with(';')
                        || rest.starts_with("--")
                        || rest.starts_with("/*")
                        || rest.starts_with("*/")
                    {
                        return Some(line[..index].trim_end());
                    }
                    // Land on the first non-blank byte next (the
                    // loop increment steps onto it), or finish.
                    index = line.len() - rest.len();
                    if index == line.len() {
                        return None;
                    }
                    index -= 1;
                }
                _ => {}
            },
        }
        index += 1;
    }
    None
}

/// Strip leading comment markers (`#`, `//`, `;`, `--`, `/*`, `*`,
/// `<!--`, repeated for `##`/`# //` forms), reporting whether any
/// were present. A commented-out credential line is still a copy of
/// the credential (issue #425), so it must normalize like the plain
/// line; the flag lets the caller keep ordinary prose comments from
/// registering (see `significant_line_forms`).
fn strip_leading_comment(line: &str) -> (&str, bool) {
    const PREFIXES: &[&str] = &["<!--", "/*", "//", "--", "#", ";", "*"];
    let mut rest = line;
    let mut commented = false;
    loop {
        rest = rest.trim_start();
        // PEM armor behind a comment marker (`# -----BEGIN …`) must
        // not lose its dashes to the `--` prefix.
        if is_pem_armor(rest) {
            return (rest.trim(), commented);
        }
        match PREFIXES.iter().find_map(|prefix| rest.strip_prefix(prefix)) {
            Some(stripped) => {
                rest = stripped;
                commented = true;
            }
            None => return (rest.trim(), commented),
        }
    }
}

/// One significant physical line: every form it registers under,
/// plus its canonical form — the trailing-comment-stripped form
/// when one registers, otherwise the sole form. The plain and
/// trailing-comment spellings of one assignment share a canonical
/// form, so they are one content for overlap counting however many
/// physical lines carry them (PR #509 review).
struct SignificantLine {
    canonical: String,
    forms: BTreeSet<String>,
}

/// Normalize one raw line for copy comparison into every form it
/// should be fingerprinted under (`None` when it is not significant).
/// Assignment lines canonicalize to `KEY=value` (key uppercased,
/// `export ` prefix, BOM, spacing around the separator, and
/// surrounding quotes removed) so trivial respellings of a copied
/// credential line still match. Leading comment markers are stripped
/// first, so a commented-out copy (`# TOKEN=…`) matches its source.
/// A trailing comment registers both the full line and the stripped
/// form, so `TOKEN=… # note` matches a plain source while a value
/// that itself contains ` # ` still matches only in full. Bare
/// tokens (PEM/base64 lines) compare as-is. Short or prose lines
/// shared by coincidence must not hide ordinary files, so a line
/// needs length and an assignment shape or no whitespace at all;
/// commented prose is held stricter still (a whitespace-bearing
/// value must look like a credential, a bare word must not be plain
/// alphabetic) so ordinary comments do not register.
fn significant_line_forms(raw: &str) -> Option<SignificantLine> {
    let line = raw.trim().trim_start_matches('\u{feff}').trim();
    // A shebang is not a commented credential.
    if line.starts_with("#!") {
        return None;
    }
    let mut variants = vec![line];
    if let Some(stripped) = strip_trailing_comment(line) {
        if stripped != line && !stripped.is_empty() {
            variants.push(stripped);
        }
    }
    let mut forms: Vec<String> = Vec::new();
    for variant in variants {
        // PEM armor starts with `--`, which the comment stripper
        // would otherwise eat; it is never a comment marker here.
        let (variant, commented) = if is_pem_armor(variant) {
            (variant, false)
        } else {
            strip_leading_comment(variant)
        };
        let variant = variant
            .strip_prefix("export ")
            .or_else(|| variant.strip_prefix("EXPORT "))
            .unwrap_or(variant)
            .trim();
        if let Some(form) = normalize_significant_line(variant, commented) {
            if !forms.contains(&form) {
                forms.push(form);
            }
        }
    }
    // Variants run full-then-stripped, so the last registered form
    // is the stripped one when it registers and the sole form
    // otherwise: that is the canonical content identity.
    let canonical = forms.last()?.clone();
    Some(SignificantLine {
        canonical,
        forms: forms.into_iter().collect(),
    })
}

fn is_pem_armor(line: &str) -> bool {
    (line.starts_with("-----BEGIN") || line.starts_with("-----END")) && line.ends_with("-----")
}

fn normalize_significant_line(line: &str, commented: bool) -> Option<String> {
    // PEM armor lines contain spaces, so neither the assignment shape
    // nor the bare-token rule below would ever record them (PR #421
    // review); keep them verbatim so a copied private-key block
    // matches on its header alone.
    if is_pem_armor(line) {
        return Some(line.to_owned());
    }
    if let Some((key, value)) = line.split_once(['=', ':']) {
        let key = key.trim().trim_matches(['"', '\'']);
        let value = value.trim().trim_matches(['"', '\'', ',', ';']);
        let key_shaped = !key.is_empty()
            && key.len() <= 64
            && key
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'));
        if key_shaped && value.len() >= 4 {
            let normalized = format!("{}={value}", key.to_ascii_uppercase());
            // Commented prose (`# note: rotate this soon`,
            // `# note = do not share`) is not a credential copy;
            // only a credential-shaped key/value registers with a
            // whitespace-bearing value. The stripped trailing-comment
            // form has no whitespace and still registers.
            if commented && value.contains(char::is_whitespace) && !credential_line(&normalized) {
                return None;
            }
            return (normalized.len() >= 12).then_some(normalized);
        }
    }
    // A commented bare word registers only when it looks like key
    // material (base64-length, or carrying digits/symbols), not
    // prose (`# congratulations`).
    let bare = line.len() >= 12
        && !line.contains(char::is_whitespace)
        && (!commented || base64_line(line) || line.chars().any(|ch| !ch.is_alphabetic()));
    bare.then(|| line.to_owned())
}

/// Comparison token for a line past `COPY_LINE_LIMIT`: the SHA-256 of
/// its trimmed bytes plus its trimmed length. The control-character
/// prefix cannot collide with a normalized assignment or bare token
/// in practice, and `credential_line` treats a shared token as a
/// credential line — an identical over-long line in a protected
/// source and a candidate is a copy, not a coincidence.
fn long_line_token(digest: &[u8], trimmed_len: usize) -> String {
    format!(
        "\u{1}long-line-sha256:{}:{trimmed_len}",
        hex::encode(digest)
    )
}

/// Merge one physical line into a content map keyed by canonical
/// form, returning how many forms (and bytes) were newly stored.
/// Plain and trailing-comment spellings of one assignment merge
/// into a single entry carrying every spelling's forms, so overlap
/// counts distinct contents, never spellings (PR #509 review).
fn merge_significant_line(
    contents: &mut BTreeMap<String, BTreeSet<String>>,
    line: &SignificantLine,
) -> (usize, usize) {
    let entry = match contents.get_mut(&line.canonical) {
        Some(entry) => entry,
        None => contents.entry(line.canonical.clone()).or_default(),
    };
    let mut added = (0usize, 0usize);
    for form in &line.forms {
        if entry.insert(form.clone()) {
            added.0 += 1;
            added.1 += form.len();
        }
    }
    added
}

/// Significant lines of an in-memory blob (base-side content, tests),
/// grouped by content: each entry is the set of forms one canonical
/// content registers under (a trailing-comment line registers its
/// full and stripped forms, and the plain spelling of the same
/// assignment merges into the same entry), so overlap counts
/// distinct contents, never forms or spellings (PR #509 review).
/// Decoding is lossy, matching the worktree stream: a non-UTF-8
/// blob (GBK/Latin-1 text) still exposes its ASCII secret lines to
/// the comparison instead of being skipped (PR #421 review).
/// Over-long lines become the same hash token the stream produces.
fn significant_lines(bytes: &[u8]) -> BTreeSet<BTreeSet<String>> {
    let mut contents = BTreeMap::new();
    for raw in bytes.split(|byte| *byte == b'\n') {
        let trimmed = raw.trim_ascii();
        let line = if trimmed.len() > COPY_LINE_LIMIT {
            let token = long_line_token(&Sha256::digest(trimmed), trimmed.len());
            Some(SignificantLine {
                canonical: token.clone(),
                forms: [token].into_iter().collect(),
            })
        } else {
            significant_line_forms(&String::from_utf8_lossy(trimmed))
        };
        if let Some(line) = line {
            merge_significant_line(&mut contents, &line);
        }
    }
    contents.into_values().collect()
}

/// Incremental scanner for one line at a time, fed in bounded chunks.
/// Only the first `COPY_LINE_LIMIT` bytes are buffered (enough to
/// normalize any line whose trimmed length fits); the whole trimmed
/// line is hashed as it passes, so an over-long line is compared by
/// token without ever being held in memory (PR #421 review).
struct LineScanner {
    buffer: Vec<u8>,
    hasher: Sha256,
    /// Hasher state at the last non-whitespace byte, captured when a
    /// trailing whitespace run starts on an already over-long line.
    trimmed_snapshot: Option<Sha256>,
    raw_len: usize,
    trimmed_len: usize,
    started: bool,
}

impl LineScanner {
    fn new() -> Self {
        Self {
            buffer: Vec::new(),
            hasher: Sha256::new(),
            trimmed_snapshot: None,
            raw_len: 0,
            trimmed_len: 0,
            started: false,
        }
    }

    /// Feed one newline-free segment of the current line.
    fn feed(&mut self, segment: &[u8]) {
        let whitespace = |byte: u8| matches!(byte, b' ' | b'\t' | b'\r' | 0x0c);
        let mut start = 0;
        while start < segment.len() {
            let is_whitespace = whitespace(segment[start]);
            let mut end = start + 1;
            while end < segment.len() && whitespace(segment[end]) == is_whitespace {
                end += 1;
            }
            let run = &segment[start..end];
            start = end;
            if !self.started {
                if is_whitespace {
                    continue;
                }
                self.started = true;
            }
            if is_whitespace
                && self.raw_len == self.trimmed_len
                && self.trimmed_len > COPY_LINE_LIMIT
            {
                self.trimmed_snapshot = Some(self.hasher.clone());
            }
            self.hasher.update(run);
            if self.buffer.len() < COPY_LINE_LIMIT {
                let take = (COPY_LINE_LIMIT - self.buffer.len()).min(run.len());
                self.buffer.extend_from_slice(&run[..take]);
            }
            self.raw_len += run.len();
            if !is_whitespace {
                self.trimmed_len = self.raw_len;
            }
        }
    }

    /// Finish the current line and return its significant forms.
    fn finish(&mut self) -> Option<SignificantLine> {
        let line = if !self.started || self.trimmed_len == 0 {
            None
        } else if self.trimmed_len > COPY_LINE_LIMIT {
            let hasher = if self.raw_len == self.trimmed_len {
                std::mem::replace(&mut self.hasher, Sha256::new())
            } else {
                // A trailing whitespace run on an over-long line always
                // captured the snapshot at its first run.
                self.trimmed_snapshot
                    .take()
                    .expect("over-long line snapshot")
            };
            let token = long_line_token(&hasher.finalize(), self.trimmed_len);
            Some(SignificantLine {
                canonical: token.clone(),
                forms: [token].into_iter().collect(),
            })
        } else {
            significant_line_forms(&String::from_utf8_lossy(&self.buffer[..self.trimmed_len]))
        };
        self.buffer.clear();
        self.hasher = Sha256::new();
        self.trimmed_snapshot = None;
        self.raw_len = 0;
        self.trimmed_len = 0;
        self.started = false;
        line
    }
}

/// Stream a file's significant lines in bounded chunks without
/// loading it whole — a newline-free multi-gigabyte candidate is
/// scanned, not buffered (PR #421 review). `on_line` is called once
/// per physical line with that line's canonical form and all of its
/// forms and may return `false` to stop early (a match or a bound
/// already decided).
fn stream_significant_lines(
    path: &Path,
    mut on_line: impl FnMut(&SignificantLine) -> bool,
) -> Result<()> {
    let mut file = fs::File::open(path)?;
    let mut scanner = LineScanner::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        let mut segment = &chunk[..read];
        while let Some(newline) = segment.iter().position(|byte| *byte == b'\n') {
            scanner.feed(&segment[..newline]);
            if let Some(line) = scanner.finish() {
                if !on_line(&line) {
                    return Ok(());
                }
            }
            segment = &segment[newline + 1..];
        }
        scanner.feed(segment);
    }
    if let Some(line) = scanner.finish() {
        on_line(&line);
    }
    Ok(())
}

/// A bare base64 line (PEM armor body): at least 32 characters of the
/// standard alphabet with only trailing padding. An assignment line
/// never matches — its `=` is internal, not padding.
fn base64_line(line: &str) -> bool {
    if line.len() < 32 {
        return false;
    }
    let body = line.trim_end_matches('=');
    line.len() - body.len() <= 2
        && body.len() >= 30
        && body
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
}

/// A shared line that is itself a credential assignment: copying even
/// one such line out of a protected file is the leak, whatever the
/// overall overlap ratio. Markers match whole `_`-separated key
/// segments (so `AUTHOR` does not trip `AUTH`) plus known compounds,
/// and a value that embeds a password in a URL or carries a known
/// token prefix counts whatever the key is called (PR #421 review:
/// `DATABASE_URL=postgres://user:pass@host` slipped past name-only
/// markers).
fn credential_line(line: &str) -> bool {
    // A shared over-long line token or a PEM base64 line is private
    // material by itself: copying one to three base64 lines out of a
    // long key block stays under the overlap ratios, so it must flag
    // on its own (PR #421 review).
    if line.starts_with("\u{1}long-line-sha256:") || base64_line(line) {
        return true;
    }
    let Some((key, value)) = line.split_once('=') else {
        return (line.starts_with("-----BEGIN") || line.starts_with("-----END"))
            && line.contains("PRIVATE KEY");
    };
    if value.len() < 8 {
        return false;
    }
    let url_password = value.split_once("://").is_some_and(|(_, rest)| {
        rest.split('@')
            .next()
            .is_some_and(|authority| authority.contains(':') && !authority.ends_with(':'))
            && rest.contains('@')
    });
    let token_prefix = [
        "sk-",
        "ghp_",
        "gho_",
        "github_pat_",
        "AKIA",
        "xoxb-",
        "xoxp-",
        "-----BEGIN",
    ]
    .iter()
    .any(|prefix| value.starts_with(prefix));
    if url_password || token_prefix {
        return true;
    }
    // Keys compare uppercased and split on every separator a config
    // format uses, so `.npmrc`'s `//registry…/:_authToken=…` (a bare
    // token whose key part carries slashes and a colon) still yields
    // its AUTHTOKEN segment (PR #421 review).
    let key = key.to_ascii_uppercase();
    const COMPOUNDS: &[&str] = &[
        "API_KEY",
        "APIKEY",
        "PRIVATE_KEY",
        "ACCESS_KEY",
        "DATABASE_URL",
        "CONNECTION_STRING",
    ];
    if COMPOUNDS.iter().any(|marker| key.contains(marker)) {
        return true;
    }
    const SEGMENTS: &[&str] = &[
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "PASSPHRASE",
        "PASS",
        "PWD",
        "KEY",
        "AUTH",
        "AUTHORIZATION",
        "AUTHTOKEN",
        "PAT",
        "BEARER",
        "SESSION",
        "COOKIE",
        "JWT",
        "DSN",
        "CREDENTIAL",
        "CREDENTIALS",
        "SIGNING",
        "ENCRYPTION",
    ];
    key.split(['_', '-', '.', '/', ':'])
        .any(|segment| SEGMENTS.contains(&segment))
}

/// Whether shared-line counts show a candidate carries a protected
/// source's content: every source line present (copy with additions),
/// a credential line shared, at least 40% shared, or four lines shared
/// outright (a few secret lines pasted into a larger file).
fn overlap_decided(source_len: usize, shared: usize, credential_shared: bool) -> bool {
    shared > 0
        && (shared == source_len
            || credential_shared
            || (shared >= 2 && shared * 5 >= source_len * 2)
            || shared >= 4)
}

fn lines_overlap(
    source: &BTreeSet<BTreeSet<String>>,
    candidate: &BTreeSet<BTreeSet<String>>,
) -> bool {
    let source_forms: BTreeSet<&str> = source
        .iter()
        .flat_map(|forms| forms.iter().map(String::as_str))
        .collect();
    let candidate_forms: BTreeSet<&str> = candidate
        .iter()
        .flat_map(|forms| forms.iter().map(String::as_str))
        .collect();
    // Entries are canonical contents (plain and trailing-comment
    // spellings already merged), and one candidate content can
    // still touch two source contents through different forms —
    // its full form is one content's stripped form and another's
    // full form. Shared therefore counts contents on both sides
    // and takes the smaller: one candidate line never counts
    // twice, however many spellings it matches (PR #509 review).
    let matched_source = source
        .iter()
        .filter(|forms| {
            forms
                .iter()
                .any(|form| candidate_forms.contains(form.as_str()))
        })
        .count();
    let matched_candidate = candidate
        .iter()
        .filter(|forms| {
            forms
                .iter()
                .any(|form| source_forms.contains(form.as_str()))
        })
        .count();
    let shared = matched_source.min(matched_candidate);
    let credential_shared = source_forms
        .intersection(&candidate_forms)
        .any(|form| credential_line(form));
    overlap_decided(source.len(), shared, credential_shared)
}

fn regular_file_len(path: &Path) -> Option<u64> {
    let meta = fs::symlink_metadata(path).ok()?;
    meta.is_file().then_some(meta.len())
}

fn file_sha256(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 8192];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// One fingerprinted protected source: size for exact-copy hashing and
/// its significant lines for overlap checks. Base-side sources also
/// carry their blob oid for exact-identity comparison.
struct SourcePrint {
    size: u64,
    path: String,
    /// Significant lines grouped by canonical content (forms per
    /// content, plain and trailing-comment spellings merged), so
    /// overlap counts contents, not forms or spellings.
    lines: BTreeSet<BTreeSet<String>>,
    oid: Option<String>,
    /// Content hash when the source bytes were already buffered
    /// (base-side prints), so exact-copy comparison never has to
    /// re-read the worktree path — which may be absent or rotated
    /// away from the base version (issue #424).
    sha256: Option<String>,
}

/// Enumerate protected sources present in the worktree — tracked,
/// untracked, or ignored — and fingerprint them. More sources (or
/// significant lines) than the bounds allow is a loud failure, never a
/// silent truncation. A source that is a symlink is followed: its
/// target content is what a copy would carry.
fn source_prints<F: Fn(&[&str]) -> Result<String>>(
    root: &Path,
    run: &F,
    is_protected: fn(&str) -> bool,
) -> Result<Vec<SourcePrint>> {
    let pathspecs = protected_source_pathspecs();
    let mut sources: BTreeSet<String> = BTreeSet::new();
    for mode in [
        &["ls-files", "--cached", "-z", "--"][..],
        &["ls-files", "--others", "--exclude-standard", "-z", "--"][..],
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "-z",
            "--",
        ][..],
    ] {
        let mut args: Vec<&str> = mode.to_vec();
        args.extend(pathspecs.iter().map(String::as_str));
        let listing = run(&args)?;
        sources.extend(
            listing
                .split_terminator('\0')
                .filter(|path| is_protected(path))
                .map(str::to_owned),
        );
    }
    ensure!(
        sources.len() <= COPY_SOURCE_LIMIT,
        "受保护文件过多（{} 个，上限 {} 个），无法可靠核对副本，拒绝继续；未指纹的包括 {}。请先清理被忽略目录中的凭据文件（如 node_modules 里的 *.pem/*.key）",
        sources.len(),
        COPY_SOURCE_LIMIT,
        sources
            .iter()
            .skip(COPY_SOURCE_LIMIT)
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("、")
    );
    let mut prints = Vec::new();
    let mut total_lines = 0usize;
    let mut total_bytes = 0usize;
    for source in sources {
        // Follow symlinks for sources; a broken link has no content.
        let Ok(meta) = fs::metadata(root.join(&source)) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let mut contents = BTreeMap::new();
        let mut over_limit = false;
        // The bounds abort the stream from inside the callback, so an
        // oversized source stops being read (and stored) at the limit
        // instead of after the whole set is built (PR #421 review).
        stream_significant_lines(&root.join(&source), |line| {
            // The bound counts newly stored forms (memory), while
            // overlap counts the distinct contents they group into;
            // a spelling that adds no new form stores nothing.
            let (added_forms, added_bytes) = merge_significant_line(&mut contents, line);
            total_lines += added_forms;
            total_bytes += added_bytes;
            if total_lines > COPY_SOURCE_LINE_LIMIT || total_bytes > COPY_SOURCE_LINE_BYTES_LIMIT {
                over_limit = true;
                return false;
            }
            true
        })
        .with_context(|| format!("无法读取受保护文件 {source} 以核对副本，拒绝继续"))?;
        ensure!(
            !over_limit,
            "受保护文件 {source} 的可比对行过多（累计超过 {} 行或 {} MiB），无法可靠核对副本，拒绝继续",
            COPY_SOURCE_LINE_LIMIT,
            COPY_SOURCE_LINE_BYTES_LIMIT / (1024 * 1024)
        );
        prints.push(SourcePrint {
            size: meta.len(),
            path: source,
            lines: contents.into_values().collect(),
            oid: None,
            sha256: None,
        });
    }
    Ok(prints)
}

/// Whether a worktree candidate file copies any fingerprinted source:
/// exact hash at the same size, or significant-line overlap streamed
/// at any size (padding past a size limit no longer evades it).
fn candidate_file_is_copy(root: &Path, prints: &[SourcePrint], candidate: &str) -> Result<bool> {
    let Some(size) = regular_file_len(&root.join(candidate)) else {
        return Ok(false);
    };
    if size == 0 {
        return Ok(false);
    }
    if prints.iter().any(|print| print.size == size) {
        let hash = file_sha256(&root.join(candidate))
            .with_context(|| format!("无法读取 {candidate} 以核对受保护文件副本"))?;
        for print in prints.iter().filter(|print| print.size == size) {
            let source_hash = match &print.sha256 {
                Some(buffered) => buffered.clone(),
                None => file_sha256(&root.join(&print.path))?,
            };
            if source_hash == hash {
                return Ok(true);
            }
        }
    }
    // Index source content forms once, each form naming the
    // distinct source contents it belongs to; the candidate streams
    // past it, so only shared contents (bounded by the source
    // total) are ever stored. Entries are canonical contents, and
    // shared is capped by the distinct candidate contents that
    // matched, so one candidate line never counts twice however
    // many spellings it matches (PR #509 review).
    let mut owners: BTreeMap<&str, Vec<(usize, usize)>> = BTreeMap::new();
    for (index, print) in prints.iter().enumerate() {
        for (line_index, forms) in print.lines.iter().enumerate() {
            for form in forms {
                owners
                    .entry(form.as_str())
                    .or_default()
                    .push((index, line_index));
            }
        }
    }
    if owners.is_empty() {
        return Ok(false);
    }
    let mut shared: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); prints.len()];
    let mut candidate_contents: Vec<BTreeSet<String>> = vec![BTreeSet::new(); prints.len()];
    let mut credential = vec![false; prints.len()];
    // Matched forms already expanded into `shared`, remembering
    // which prints each one touches so a later spelling of a new
    // candidate content still counts that content without
    // re-expanding the form's owners.
    let mut seen: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut matched = false;
    stream_significant_lines(&root.join(candidate), |line| {
        let mut touched: BTreeSet<usize> = BTreeSet::new();
        for form in &line.forms {
            if let Some(indexes) = seen.get(form) {
                touched.extend(indexes.iter().copied());
                continue;
            }
            let Some(indexes) = owners.get(form.as_str()) else {
                continue;
            };
            let mut prints_touched: Vec<usize> = Vec::new();
            for &(index, line_index) in indexes {
                shared[index].insert(line_index);
                credential[index] |= credential_line(form);
                if prints_touched.last() != Some(&index) {
                    prints_touched.push(index);
                }
            }
            touched.extend(prints_touched.iter().copied());
            seen.insert(form.clone(), prints_touched);
        }
        for index in touched {
            if !candidate_contents[index].contains(&line.canonical) {
                candidate_contents[index].insert(line.canonical.clone());
            }
            let shared_count = shared[index].len().min(candidate_contents[index].len());
            if overlap_decided(prints[index].lines.len(), shared_count, credential[index]) {
                matched = true;
                return false;
            }
        }
        true
    })
    .with_context(|| format!("无法读取 {candidate} 以核对受保护文件副本"))?;
    Ok(matched)
}

/// Candidates whose content copies a protected file present in the
/// worktree (issue #270). Rename/copy detection in git only sees
/// sources in the base tree, so an untracked or ignored `.env` copied
/// to `notes.txt` (or renamed and recreated) showed up as an ordinary
/// added file and leaked through diff, model review, and checkpoints.
/// Compare candidate content against every protected source currently
/// in the worktree by exact hash and by significant-line overlap. A
/// protected file renamed away with no copy left behind leaves no
/// source to compare against and is indistinguishable from authoring
/// the file; that residual is documented on the PR. Candidate
/// symlinks are skipped: git stores the link target path, not the
/// target content, on these routes.
fn protected_copy_paths<F: Fn(&[&str]) -> Result<String>>(
    root: &Path,
    run: &F,
    candidates: &[String],
    is_protected: fn(&str) -> bool,
) -> Result<BTreeSet<String>> {
    protected_copy_paths_with_extra_prints(root, run, candidates, is_protected, &[])
}

/// As `protected_copy_paths`, plus already-fingerprinted sources the
/// worktree enumeration cannot see — the staged version of a
/// protected file whose worktree copy has since been rolled back
/// (issue #489). Without the staged prints, a worktree copy of the
/// staged secret entered the checkpoint snapshot unchecked, and the
/// staged-index check then exempted the same content for matching
/// the snapshot.
fn protected_copy_paths_with_extra_prints<F: Fn(&[&str]) -> Result<String>>(
    root: &Path,
    run: &F,
    candidates: &[String],
    is_protected: fn(&str) -> bool,
    extra_prints: &[SourcePrint],
) -> Result<BTreeSet<String>> {
    let candidates: Vec<&String> = candidates
        .iter()
        .filter(|path| !is_protected(path))
        .collect();
    if candidates.is_empty() {
        return Ok(BTreeSet::new());
    }
    let prints = source_prints(root, run, is_protected)?;
    let mut flagged = BTreeSet::new();
    for candidate in candidates {
        if candidate_file_is_copy(root, &prints, candidate)?
            || candidate_file_is_copy(root, extra_prints, candidate)?
        {
            flagged.insert(candidate.clone());
        }
    }
    Ok(flagged)
}

/// Copy check for the auto-commit path (issue #424): candidates are
/// worktree files about to enter the commit tree, compared against
/// protected sources in the worktree and in HEAD. The HEAD side
/// enumerates the tree with the exact predicate, backstopping the
/// worktree side's pathspec approximation for tracked sources
/// (issue #441). Unlike review, a candidate whose
/// HEAD version was a copy but whose worktree version is cleaned (or
/// deleted) is not flagged: committing the cleanup is the fix, not
/// the leak.
fn protected_commit_copy_paths<
    F: Fn(&[&str]) -> Result<String>,
    G: Fn(&[&str]) -> Result<Vec<u8>>,
>(
    root: &Path,
    run: &F,
    run_bytes: &G,
    head: &str,
    candidates: &[String],
) -> Result<BTreeSet<String>> {
    let candidates: Vec<&String> = candidates
        .iter()
        .filter(|path| !protected_path(path))
        .collect();
    if candidates.is_empty() {
        return Ok(BTreeSet::new());
    }
    let mut prints = source_prints(root, run, protected_path)?;
    prints.extend(base_source_prints(run, run_bytes, head, protected_path)?);
    let mut flagged = BTreeSet::new();
    for candidate in candidates {
        if candidate_file_is_copy(root, &prints, candidate)? {
            flagged.insert(candidate.clone());
        }
    }
    Ok(flagged)
}

/// Fingerprint the protected sources committed in the base tree
/// itself. When source and copy are deleted together (or the source
/// was rotated away) the worktree holds nothing to compare against,
/// but the base still does (PR #421 review). The same bounds as the
/// worktree side fail closed with a loud error: too many sources, a
/// source blob too large to buffer, or too many significant lines.
fn base_source_prints<F: Fn(&[&str]) -> Result<String>, G: Fn(&[&str]) -> Result<Vec<u8>>>(
    run: &F,
    run_bytes: &G,
    base: &str,
    is_protected: fn(&str) -> bool,
) -> Result<Vec<SourcePrint>> {
    source_prints_from_entries(run, run_bytes, &tree_entries(run, base)?, is_protected)
}

/// Same fingerprinting over explicit (mode, oid, path) entries, so the
/// staged index can be checked without first writing a tree that
/// references protected blobs (issue #363).
fn source_prints_from_entries<
    F: Fn(&[&str]) -> Result<String>,
    G: Fn(&[&str]) -> Result<Vec<u8>>,
>(
    run: &F,
    run_bytes: &G,
    entries: &[(String, String, String)],
    is_protected: fn(&str) -> bool,
) -> Result<Vec<SourcePrint>> {
    let mut prints = Vec::new();
    let mut seen_oids: BTreeSet<String> = BTreeSet::new();
    let mut total_lines = 0usize;
    let mut total_bytes = 0usize;
    for (mode, oid, path) in entries {
        // Symlink blobs hold a target path, gitlinks a commit; neither
        // carries secret content a copy could be compared against.
        if !is_protected(path) || mode == "120000" || mode == "160000" {
            continue;
        }
        if !seen_oids.insert(oid.clone()) {
            continue;
        }
        let size: u64 = run(&["cat-file", "-s", oid])?
            .parse()
            .with_context(|| format!("无法读取基准中受保护文件 {path} 的大小"))?;
        if size == 0 {
            continue;
        }
        ensure!(
            size <= COPY_BASE_BLOB_LIMIT,
            "基准中受保护文件 {path} 过大（{size} 字节，上限 {} MiB），无法可靠核对副本，拒绝继续",
            COPY_BASE_BLOB_LIMIT / (1024 * 1024)
        );
        ensure!(
            prints.len() < COPY_SOURCE_LIMIT,
            "基准中受保护文件过多（超过 {} 个），无法可靠核对副本，拒绝继续；未指纹的包括 {path}",
            COPY_SOURCE_LIMIT
        );
        let content = run_bytes(&["cat-file", "-p", oid])
            .with_context(|| format!("无法读取基准中受保护文件 {path} 以核对副本，拒绝继续"))?;
        let lines = significant_lines(&content);
        // The bound counts stored forms (memory), as on the worktree
        // side; overlap counts the distinct contents they group into.
        total_lines += lines.iter().map(BTreeSet::len).sum::<usize>();
        total_bytes += lines
            .iter()
            .flat_map(|forms| forms.iter())
            .map(String::len)
            .sum::<usize>();
        ensure!(
            total_lines <= COPY_SOURCE_LINE_LIMIT
                && total_bytes <= COPY_SOURCE_LINE_BYTES_LIMIT,
            "基准中受保护文件 {path} 的可比对行过多（累计超过 {} 行或 {} MiB），无法可靠核对副本，拒绝继续",
            COPY_SOURCE_LINE_LIMIT,
            COPY_SOURCE_LINE_BYTES_LIMIT / (1024 * 1024)
        );
        prints.push(SourcePrint {
            size,
            path: path.clone(),
            lines,
            oid: Some(oid.clone()),
            sha256: Some(hex::encode(Sha256::digest(&content))),
        });
    }
    Ok(prints)
}

/// Base-side counterparts of `protected_copy_paths` (PR #421 review):
/// a copy already committed into the base leaks through the deletion
/// lines of a `D` entry, or the removed lines of an `M` entry, even
/// when the worktree side no longer contains the secret. Compare each
/// base blob against the worktree sources and the base's own
/// protected sources — exact blob identity, otherwise
/// significant-line overlap over lossy-decoded bytes, so a non-UTF-8
/// copy (GBK/Latin-1 text around ASCII secret lines, which git still
/// diffs as text) is caught too. A candidate blob too large to
/// buffer is flagged rather than read; any other `cat-file` failure
/// fails closed instead of silently passing the candidate.
fn protected_base_copy_paths<
    F: Fn(&[&str]) -> Result<String>,
    G: Fn(&[&str]) -> Result<Vec<u8>>,
>(
    root: &Path,
    run: &F,
    run_bytes: &G,
    base: &str,
    candidates: &[String],
    is_protected: fn(&str) -> bool,
) -> Result<BTreeSet<String>> {
    let candidates: Vec<&String> = candidates
        .iter()
        .filter(|path| !is_protected(path))
        .collect();
    if candidates.is_empty() {
        return Ok(BTreeSet::new());
    }
    let prints = source_prints(root, run, is_protected)?;
    let base_prints = base_source_prints(run, run_bytes, base, is_protected)?;
    let mut pairs: Vec<(String, String)> = Vec::new();
    for candidate in candidates {
        let spec = format!("{base}:{candidate}");
        if let Ok(oid) = run(&["rev-parse", "--verify", "--quiet", &spec]) {
            pairs.push((candidate.clone(), oid));
        }
    }
    protected_copy_oids(run, run_bytes, &pairs, &prints, &base_prints)
}

/// Copy check over explicit (path, oid) candidate blobs against
/// already-fingerprinted sources, so staged blobs can be checked by
/// the oid the user's own `git add` created — no new object is
/// written for a protected or copied blob (issue #363).
fn protected_copy_oids<F: Fn(&[&str]) -> Result<String>, G: Fn(&[&str]) -> Result<Vec<u8>>>(
    run: &F,
    run_bytes: &G,
    candidates: &[(String, String)],
    prints: &[SourcePrint],
    base_prints: &[SourcePrint],
) -> Result<BTreeSet<String>> {
    if prints.is_empty() && base_prints.is_empty() {
        return Ok(BTreeSet::new());
    }
    let mut flagged = BTreeSet::new();
    for (candidate, oid) in candidates {
        let kind = run(&["cat-file", "-t", oid])
            .with_context(|| format!("无法核对 {candidate} 在基准中的类型，拒绝继续"))?;
        if kind != "blob" {
            continue;
        }
        let size: u64 = run(&["cat-file", "-s", oid])?
            .parse()
            .with_context(|| format!("无法读取 {candidate} 在基准中的大小"))?;
        if size == 0 {
            continue;
        }
        if size > COPY_BASE_BLOB_LIMIT {
            flagged.insert(candidate.clone());
            continue;
        }
        // Exact copy: the base blob is byte-identical to a source, on
        // either side of the diff.
        let mut exact = base_prints
            .iter()
            .any(|print| print.oid.as_deref() == Some(oid.as_str()));
        if !exact {
            for print in prints.iter().filter(|print| print.size == size) {
                if run(&["hash-object", "--", &print.path])? == *oid {
                    exact = true;
                    break;
                }
            }
        }
        if exact {
            flagged.insert(candidate.clone());
            continue;
        }
        let content = run_bytes(&["cat-file", "-p", oid])
            .with_context(|| format!("无法读取 {candidate} 在基准中的内容以核对副本，拒绝继续"))?;
        let lines = significant_lines(&content);
        if prints
            .iter()
            .chain(base_prints.iter())
            .any(|print| !print.lines.is_empty() && lines_overlap(&print.lines, &lines))
        {
            flagged.insert(candidate.clone());
        }
    }
    Ok(flagged)
}

/// Candidate paths from `diff --name-status` entries whose worktree
/// content would be exposed: added/modified/type-changed files and
/// rename/copy targets.
fn exposed_candidate_paths(entries: &[(String, Vec<String>)]) -> Vec<String> {
    entries
        .iter()
        .filter_map(|(code, paths)| {
            if code.starts_with(['A', 'M', 'T']) {
                paths.first().cloned()
            } else if code.starts_with(['R', 'C']) {
                paths.get(1).cloned()
            } else {
                None
            }
        })
        .collect()
}

/// Candidate paths whose base-side content a diff would expose as
/// removed lines: deleted/modified/type-changed files and rename/copy
/// sources.
fn base_candidate_paths(entries: &[(String, Vec<String>)]) -> Vec<String> {
    entries
        .iter()
        .filter_map(|(code, paths)| {
            if code.starts_with(['D', 'M', 'T', 'R', 'C']) {
                paths.first().cloned()
            } else {
                None
            }
        })
        .collect()
}

/// Run `prefix` plus literal pathspecs for `paths`, chunked so a long
/// file list cannot exceed the Windows command-line limit.
fn run_literal_paths<F: Fn(&[&str]) -> Result<String>>(
    run: &F,
    prefix: &[&str],
    paths: &[String],
) -> Result<()> {
    let mut chunk: Vec<String> = Vec::new();
    let mut chunk_len = 0usize;
    let flush = |chunk: &mut Vec<String>| -> Result<()> {
        if chunk.is_empty() {
            return Ok(());
        }
        let mut args: Vec<&str> = prefix.to_vec();
        args.push("--");
        args.extend(chunk.iter().map(String::as_str));
        run(&args)?;
        chunk.clear();
        Ok(())
    };
    for path in paths {
        let spec = format!(":(literal){path}");
        if !chunk.is_empty() && (chunk.len() >= 100 || chunk_len + spec.len() > 6000) {
            flush(&mut chunk)?;
            chunk_len = 0;
        }
        chunk_len += spec.len();
        chunk.push(spec);
    }
    flush(&mut chunk)
}

/// Index entries as (mode, oid, path); unmerged entries are rejected so
/// callers never silently drop a conflict stage.
fn index_entries<F: Fn(&[&str]) -> Result<String>>(
    run: &F,
) -> Result<Vec<(String, String, String)>> {
    parse_index_entries(run, false)
}

/// Index entries including unmerged conflict stages, for fingerprinting
/// staged protected sources when no staged snapshot can be recorded
/// (issue #489): each stage is a staged version a worktree copy could
/// carry into the snapshot.
fn index_entries_including_unmerged<F: Fn(&[&str]) -> Result<String>>(
    run: &F,
) -> Result<Vec<(String, String, String)>> {
    parse_index_entries(run, true)
}

fn parse_index_entries<F: Fn(&[&str]) -> Result<String>>(
    run: &F,
    include_unmerged: bool,
) -> Result<Vec<(String, String, String)>> {
    let listing = run(&["ls-files", "-s", "-z"])?;
    let mut entries = Vec::new();
    for entry in listing.split_terminator('\0') {
        let (meta, path) = entry.split_once('\t').context("索引清单不完整")?;
        let mut fields = meta.split(' ');
        let (mode, oid, stage) = (
            fields.next().context("索引清单不完整")?,
            fields.next().context("索引清单不完整")?,
            fields.next().context("索引清单不完整")?,
        );
        ensure!(
            include_unmerged || stage == "0",
            "存在未合并的索引条目：{path}"
        );
        entries.push((mode.to_owned(), oid.to_owned(), path.to_owned()));
    }
    Ok(entries)
}

/// Tree entries as (mode, oid, path) for a tree-ish.
fn tree_entries<F: Fn(&[&str]) -> Result<String>>(
    run: &F,
    treeish: &str,
) -> Result<Vec<(String, String, String)>> {
    let listing = run(&["ls-tree", "-r", "-z", treeish])?;
    let mut entries = Vec::new();
    for entry in listing.split_terminator('\0') {
        let (meta, path) = entry.split_once('\t').context("树清单不完整")?;
        let mut fields = meta.split(' ');
        let (mode, _kind, oid) = (
            fields.next().context("树清单不完整")?,
            fields.next().context("树清单不完整")?,
            fields.next().context("树清单不完整")?,
        );
        entries.push((mode.to_owned(), oid.to_owned(), path.to_owned()));
    }
    Ok(entries)
}

/// Remove `remove` entries from the index, then re-add `keep` by oid.
/// Worktree files are never touched.
fn replace_index_entries<F: Fn(&[&str]) -> Result<String>>(
    run: &F,
    remove: &[String],
    keep: &[(String, String, String)],
) -> Result<()> {
    run_literal_paths(run, &["rm", "--cached", "-f", "-q"], remove)?;
    // Chunk by cumulative argument length like `run_literal_paths`:
    // this now rewrites the whole index, so a fixed entry count with
    // long paths could exceed the Windows command-line limit.
    let flush = |chunk: &mut Vec<&(String, String, String)>| -> Result<()> {
        if chunk.is_empty() {
            return Ok(());
        }
        let mut args: Vec<&str> = vec!["update-index", "--add"];
        for (mode, oid, path) in chunk.iter() {
            args.extend(["--cacheinfo", mode, oid, path]);
        }
        run(&args)?;
        chunk.clear();
        Ok(())
    };
    let mut chunk: Vec<&(String, String, String)> = Vec::new();
    let mut chunk_len = 0usize;
    for entry in keep {
        // "--cacheinfo" plus mode/oid/path and separator margin.
        let entry_len = 16 + entry.0.len() + entry.1.len() + entry.2.len();
        if !chunk.is_empty() && (chunk.len() >= 100 || chunk_len + entry_len > 6000) {
            flush(&mut chunk)?;
            chunk_len = 0;
        }
        chunk_len += entry_len;
        chunk.push(entry);
    }
    flush(&mut chunk)
}

/// Replace the index's protected entries with exactly `keep`: remove every
/// protected entry (and every preserved entry, issue #272), then
/// re-add the kept ones by oid. Worktree files are never touched (temp
/// index only, except when syncing the real index after a restore).
/// `preserved` holds the current protected/copy paths
/// that must stay untouched: entries under one (a preserved path
/// replaced by a directory, its inner files entered via add) and
/// ancestors of one (a tracked file replaced by a directory holding
/// a protected file or copy) leave with it, or read-tree tries to
/// replace the directory (PR #423 review).
fn set_protected_index_entries<F: Fn(&[&str]) -> Result<String>>(
    run: &F,
    keep: &[(String, String, String)],
    preserved: &BTreeSet<String>,
) -> Result<()> {
    let current: Vec<String> = index_entries(run)?
        .into_iter()
        .map(|(_, _, path)| path)
        .filter(|path| {
            protected_path(path)
                || preserved.contains(path)
                || preserved
                    .iter()
                    .any(|kept| path.starts_with(&format!("{kept}/")))
                || preserved
                    .iter()
                    .any(|kept| kept.starts_with(&format!("{path}/")))
        })
        .collect();
    // A kept entry that is now an ancestor of a preserved path (the
    // tracked file became a directory) must not come back either.
    let keep: Vec<(String, String, String)> = keep
        .iter()
        .filter(|(_, _, path)| {
            !preserved
                .iter()
                .any(|kept| kept.starts_with(&format!("{path}/")))
        })
        .cloned()
        .collect();
    replace_index_entries(run, &current, &keep)
}

/// Restore resets the real index, which would silently clear merge
/// conflict stages that no snapshot can represent (write-tree refuses
/// unmerged entries). Reject before anything is touched (issue #363).
fn ensure_no_unmerged_index(path: &Path) -> Result<()> {
    let unmerged = git(path, &["ls-files", "-u", "-z"])?;
    if let Some(first) = unmerged.split_terminator('\0').next() {
        let conflicted = first.split_once('\t').map_or(first, |(_, path)| path);
        bail!(
            "存在未合并的暂存冲突（{conflicted}），恢复会清除冲突状态，请先解决冲突或取消暂存后再恢复"
        );
    }
    Ok(())
}

/// Real index entries, or `None` when the index is unmerged: a plain
/// checkpoint still snapshots the worktree, it just cannot record the
/// conflict stages (restore rejects that state up front instead).
fn real_index_entries(path: &Path) -> Result<Option<Vec<(String, String, String)>>> {
    if !git(path, &["ls-files", "-u", "-z"])?.is_empty() {
        return Ok(None);
    }
    let run = |args: &[&str]| git(path, args);
    Ok(Some(index_entries(&run)?))
}

/// Fingerprints of the protected versions currently staged in the
/// real index, so checkpoint creation and restore can copy-check
/// worktree candidates against them as well as the worktree sources
/// (issue #489). `entries` is the already-captured staged state;
/// `None` (unmerged index at creation, or restore, which rejects
/// unmerged up front) reads the real index directly, conflict stages
/// included. No non-protected candidate means nothing to check, so
/// an oversized staged protected blob only fails the operation when
/// a candidate actually needs vetting against it.
fn staged_protected_prints<F: Fn(&[&str]) -> Result<String>, G: Fn(&[&str]) -> Result<Vec<u8>>>(
    path: &Path,
    run: &F,
    run_bytes: &G,
    entries: Option<&[(String, String, String)]>,
    candidates: &[String],
) -> Result<Vec<SourcePrint>> {
    if !candidates.iter().any(|path| !protected_path(path)) {
        return Ok(Vec::new());
    }
    match entries {
        Some(entries) => source_prints_from_entries(run, run_bytes, entries, protected_path),
        None => {
            let real_run = |args: &[&str]| git(path, args);
            let entries = index_entries_including_unmerged(&real_run)?;
            source_prints_from_entries(run, run_bytes, &entries, protected_path)
        }
    }
}

/// Build the sanitized staged-index tree for a checkpoint (issue
/// #363): the safety snapshot only captured worktree content, so a
/// staged version differing from the worktree (MM) was lost when
/// restore reset the real index. Recording the index tree alongside
/// the worktree tree makes the staged state recoverable. Protected
/// paths and copies of protected files are pinned to their HEAD
/// version exactly like the worktree snapshot, so no protected blob
/// becomes reachable from the checkpoint; only oids the user's own
/// staging already created are referenced, nothing new is hashed.
/// Returns `None` when nothing is staged beyond HEAD.
fn staged_index_tree<F: Fn(&[&str]) -> Result<String>, G: Fn(&[&str]) -> Result<Vec<u8>>>(
    path: &Path,
    run: &F,
    run_bytes: &G,
    entries: &[(String, String, String)],
    snapshot_tree: &str,
) -> Result<Option<String>> {
    let head_entries = tree_entries(run, "HEAD")?;
    if entries == head_entries.as_slice() {
        return Ok(None);
    }
    let head_oids: BTreeMap<&str, &str> = head_entries
        .iter()
        .map(|(_, oid, path)| (path.as_str(), oid.as_str()))
        .collect();
    let snapshot_oids: BTreeMap<String, String> = tree_entries(run, snapshot_tree)?
        .into_iter()
        .map(|(_, oid, path)| (path, oid))
        .collect();
    // Only staged blobs that would newly become reachable need the
    // copy check: equal to the snapshot means the worktree route
    // already vetted that content against both the worktree and the
    // staged protected sources (issue #489), equal to HEAD means it
    // is already in history.
    let candidates: Vec<(String, String)> = entries
        .iter()
        .filter(|(mode, oid, path)| {
            // Gitlinks and sparse directory entries carry no file
            // content to copy-check; a gitlink oid usually lives
            // only in the submodule repository, so probing it with
            // cat-file would fail and refuse the whole checkpoint.
            mode != "160000"
                && mode != "040000"
                && !protected_path(path)
                && snapshot_oids.get(path) != Some(oid)
                && head_oids.get(path.as_str()) != Some(&oid.as_str())
        })
        .map(|(_, oid, path)| (path.clone(), oid.clone()))
        .collect();
    let mut copies = BTreeSet::new();
    if !candidates.is_empty() {
        let prints = source_prints(path, run, protected_path)?;
        let staged_prints = source_prints_from_entries(run, run_bytes, entries, protected_path)?;
        if !prints.is_empty() || !staged_prints.is_empty() {
            // A staged blob too large to compare would be flagged as
            // a copy and silently dropped from the snapshot; refuse
            // loudly instead so the user can unstage it first.
            let candidate_paths: BTreeSet<&str> =
                candidates.iter().map(|(path, _)| path.as_str()).collect();
            for (mode, oid, candidate) in entries
                .iter()
                .filter(|(_, _, path)| candidate_paths.contains(path.as_str()))
            {
                if mode == "100644" || mode == "100755" {
                    let size: u64 = run(&["cat-file", "-s", oid])?
                        .parse()
                        .with_context(|| format!("无法读取暂存文件 {candidate} 的大小"))?;
                    ensure!(
                        size <= COPY_BASE_BLOB_LIMIT,
                        "暂存文件 {candidate} 过大（{size} 字节，上限 {} MiB），无法核对是否为受保护文件副本，拒绝创建 Checkpoint，请先取消暂存该文件",
                        COPY_BASE_BLOB_LIMIT / (1024 * 1024)
                    );
                }
            }
            copies = protected_copy_oids(run, run_bytes, &candidates, &prints, &staged_prints)?;
        }
    }
    run(&["read-tree", "--empty"])?;
    replace_index_entries(run, &[], entries)?;
    let remove: Vec<String> = entries
        .iter()
        .map(|(_, _, path)| path.clone())
        .filter(|path| protected_path(path) || copies.contains(path))
        .collect();
    let keep: Vec<(String, String, String)> = head_entries
        .into_iter()
        .filter(|(_, _, path)| protected_path(path) || copies.contains(path))
        .collect();
    replace_index_entries(run, &remove, &keep)?;
    let tree = run(&["write-tree"])?;
    let head_tree = run(&["rev-parse", "--verify", "HEAD^{tree}"])?;
    Ok((tree != head_tree).then_some(tree))
}

fn checked_restore_tree(
    reference: &str,
    run: impl Fn(&[&str]) -> Result<String>,
) -> Result<String> {
    ensure!(
        reference.starts_with("refs/vela/checkpoints/"),
        "无效检查点"
    );
    // Git can overwrite ignored files even in merge mode. They are not
    // present in the safety snapshot, so reject exact and file/dir overlaps.
    // Protected paths are exempt: restore preserves the current protected
    // files instead of applying the checkpoint's copies (issue #120).
    let tree = run(&["rev-parse", "--verify", &format!("{reference}^{{tree}}")])?;
    let paths = run(&["ls-tree", "-r", "--name-only", "-z", &tree])?;
    let restored_paths = paths
        .split_terminator('\0')
        .filter(|path| !protected_path(path))
        .map(worktree_path_key)
        .collect();
    let ignored = run(&[
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "-z",
    ])?;
    if let Some(path) = ignored
        .split_terminator('\0')
        .find(|path| would_replace_ignored(path, &restored_paths))
    {
        bail!("回退会覆盖已忽略、且未备份的文件：{path}");
    }
    Ok(tree)
}

pub(crate) fn check_checkpoint_restore(path: &Path, reference: &str) -> Result<()> {
    // Read-only against the user's worktree and real index. Reject before the
    // safety snapshot changes which checkpoint is the most recent one.
    ensure_no_unmerged_index(path)?;
    let directory = index_directory(path)?;
    let index = directory.path().join("index");
    let run = |args: &[&str]| git_env(path, args, Some(&index));
    run(&["read-tree", "HEAD"])?;
    checked_restore_tree(reference, run)?;
    Ok(())
}

/// Copy the objects reachable from a checkpoint commit created in
/// the temporary object directory into the real one (issue #272).
/// Only reachable objects move: a protected blob hashed as a side
/// effect of index refresh or a recursive ancestor add stays in the
/// temporary directory and is discarded with it. Objects already in
/// the real directory (reachable from HEAD, or the pinned HEAD
/// protected entries) are not in the temporary directory and are
/// skipped. New objects are loose files; each is copied to a
/// temporary name in its fan-out directory and renamed into place so
/// a partial copy never appears as a corrupt object.
fn persist_checkpoint_objects<F: Fn(&[&str]) -> Result<String>>(
    run: &F,
    temp_objects: &Path,
    real_objects: &Path,
    commit: &str,
) -> Result<()> {
    let listing = run(&["rev-list", "--objects", commit, "--not", "HEAD"])?;
    for line in listing.lines() {
        let oid = line.split_whitespace().next().unwrap_or_default();
        ensure!(
            oid.len() >= 4 && oid.chars().all(|ch| ch.is_ascii_hexdigit()),
            "检查点对象清单不完整：{line}"
        );
        let (fanout, rest) = oid.split_at(2);
        let source = temp_objects.join(fanout).join(rest);
        if !source.is_file() {
            continue;
        }
        let target_dir = real_objects.join(fanout);
        let target = target_dir.join(rest);
        if target.exists() {
            continue;
        }
        fs::create_dir_all(&target_dir)
            .with_context(|| format!("无法创建对象目录 {}", target_dir.display()))?;
        let staging = target_dir.join(format!("tmp_obj_vela_{}_{oid}", std::process::id()));
        if staging.exists() {
            make_writable(&staging);
            fs::remove_file(&staging).ok();
        }
        fs::copy(&source, &staging)
            .with_context(|| format!("无法复制检查点对象 {oid} 到真实对象库"))?;
        if let Err(error) = fs::rename(&staging, &target) {
            make_writable(&staging);
            fs::remove_file(&staging).ok();
            if !target.exists() {
                return Err(error)
                    .with_context(|| format!("无法把检查点对象 {oid} 放入真实对象库"));
            }
        }
    }
    Ok(())
}

// The Unix world-writable concern does not apply: the body is
// Windows-only and the file is about to be deleted.
#[allow(clippy::permissions_set_readonly_false)]
fn make_writable(path: &Path) {
    // Only Windows needs this: a read-only file cannot be deleted
    // there, while on Unix deletion depends on the directory.
    #[cfg(windows)]
    if let Ok(metadata) = fs::metadata(path) {
        let mut permissions = metadata.permissions();
        if permissions.readonly() {
            permissions.set_readonly(false);
            fs::set_permissions(path, permissions).ok();
        }
    }
    #[cfg(not(windows))]
    let _ = path;
}

/// Remove the temporary index/object directory explicitly and
/// loudly (PR #423 review): it can hold hashed secret blobs, and
/// loose objects are read-only, which can make a silent drop leave
/// them behind under `.git` on Windows.
fn close_temp_index_dir(dir: tempfile::TempDir) -> Result<()> {
    fn make_tree_writable(path: &Path) {
        make_writable(path);
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                make_tree_writable(&entry.path());
            }
        }
    }
    make_tree_writable(dir.path());
    dir.close().context(
        "无法删除 Checkpoint 临时目录，其中可能残留受保护文件内容，请手动清理 .git 下的 vela-index-* 目录",
    )
}

/// The staged-index tree recorded in a checkpoint's second parent
/// (issue #363), or `None` for checkpoints created before staged
/// content was recorded. The marker message ties the parent to this
/// exact checkpoint reference; anything else is not treated as a
/// staged snapshot.
fn checkpoint_staged_tree<F: Fn(&[&str]) -> Result<String>>(
    run: &F,
    reference: &str,
) -> Result<Option<String>> {
    let parents = run(&["rev-list", "--parents", "-n", "1", reference])?;
    let Some(second) = parents.split_whitespace().nth(2) else {
        return Ok(None);
    };
    let message = run(&["log", "-1", "--format=%B", second])?;
    if message.trim() != format!("{reference} index") {
        return Ok(None);
    }
    Ok(Some(run(&[
        "rev-parse",
        "--verify",
        &format!("{second}^{{tree}}"),
    ])?))
}

pub fn checkpoint(path: &Path, reference: &str, restore: bool) -> Result<()> {
    ensure!(
        reference.starts_with("refs/vela/checkpoints/"),
        "无效检查点"
    );
    let dir = index_directory(path)?;
    let result = checkpoint_inner(path, reference, restore, &dir);
    let cleanup = close_temp_index_dir(dir);
    match (result, cleanup) {
        (Ok(()), Err(cleanup)) => {
            Err(cleanup
                .context("快照已创建或回退完成，但临时目录清理失败，请按提示手动清理残留文件"))
        }
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) => Err(error),
        (Err(error), Err(cleanup)) => Err(error.context(format!("{cleanup:#}"))),
    }
}

fn checkpoint_inner(
    path: &Path,
    reference: &str,
    restore: bool,
    dir: &tempfile::TempDir,
) -> Result<()> {
    let temp = dir.path().join("index");
    // Neither restore nor creation may persist a protected blob
    // (issue #272): even with protected paths excluded from the add
    // below, git may still hash a tracked protected file while
    // refreshing the stat-less temp index, verifying it is up to
    // date, or recursively adding an ancestor directory, writing
    // its blob as a dangling object. Run every command against a
    // temporary object directory with the real one as a read-only
    // alternate, so anything written as a side effect is discarded
    // with the temp directory. Creation then copies back only the
    // objects reachable from the checkpoint commit
    // (`persist_checkpoint_objects`), which by construction excludes
    // protected paths and their copies.
    let temp_objects = dir.path().join("objects");
    fs::create_dir_all(temp_objects.join("info"))?;
    let common = git(
        path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let real_objects = Path::new(&common).join("objects");
    // Write the raw path bytes instead of `display().to_string()`, which
    // replaces non-UTF-8 Windows path characters with U+FFFD and would
    // silently point alternates at a nonexistent directory.
    let mut alternates = real_objects.as_os_str().as_encoded_bytes().to_vec();
    if cfg!(windows) {
        for byte in &mut alternates {
            if *byte == b'\\' {
                *byte = b'/';
            }
        }
    }
    alternates.push(b'\n');
    fs::write(temp_objects.join("info").join("alternates"), &alternates)?;
    let run =
        |args: &[&str]| git_env_objects(path, args, Some(&temp), Some(temp_objects.as_path()));
    let run_real = |args: &[&str]| git_env(path, args, Some(&temp));
    run(&["read-tree", "HEAD"])?;
    if restore {
        // Defense in depth: check_checkpoint_restore already rejected
        // this before the safety snapshot, but never clear conflict
        // stages even if the index changed in between (issue #363).
        ensure_no_unmerged_index(path)?;
        // A checkpoint that recorded staged content carries it as a
        // second parent (issue #363); resolve it before touching the
        // worktree so a malformed snapshot fails with staging intact.
        let staged_tree = checkpoint_staged_tree(&run, reference)?;
        // Protected files are not checkpoint-managed (issue #120): build
        // the effective tree from the checkpoint but with the current
        // worktree's protected entries, so restore neither resurrects a
        // deleted secret from an old checkpoint nor deletes/overwrites
        // the current one. The current entries are never hashed into the
        // object store (issue #272): like checkpoint creation, the add
        // that snapshots the current worktree excludes protected paths
        // and their copies, so the temp index and the effective tree
        // only reference oids already in HEAD (tracked files) or omit
        // the path entirely (untracked files). Matching entries on both
        // sides leave the worktree file untouched, whatever its current
        // content; a deleted protected file is absent from both sides
        // and stays deleted.
        let tree = checked_restore_tree(reference, run)?;
        let candidates = run(&[
            "ls-files",
            "--modified",
            "--others",
            "--exclude-standard",
            "-z",
        ])?;
        let candidate_paths: Vec<String> = candidates
            .split_terminator('\0')
            .map(str::to_owned)
            .collect();
        // Copies of protected files are preserved like the originals
        // (issue #270): they were excluded from the checkpoint, so
        // applying the checkpoint tree must not delete or overwrite
        // the current copy either. A copy committed since the
        // checkpoint is not a modified/untracked candidate, so paths
        // whose HEAD entry differs from the checkpoint tree are
        // content-checked as well.
        let head_entries = tree_entries(&run, "HEAD")?;
        let head_oids: BTreeMap<&str, &str> = head_entries
            .iter()
            .map(|(_, oid, path)| (path.as_str(), oid.as_str()))
            .collect();
        let checkpoint_oids: BTreeMap<String, String> = tree_entries(&run, &tree)?
            .into_iter()
            .map(|(_, oid, path)| (path, oid))
            .collect();
        let mut detection: BTreeSet<String> = candidate_paths.iter().cloned().collect();
        for (path, oid) in &checkpoint_oids {
            if head_oids.get(path.as_str()) != Some(&oid.as_str()) {
                detection.insert(path.clone());
            }
        }
        for (path, oid) in &head_oids {
            if checkpoint_oids.get(*path).map(String::as_str) != Some(*oid) {
                detection.insert((*path).to_owned());
            }
        }
        let detection: Vec<String> = detection.into_iter().collect();
        // A copy of the staged protected version is preserved too
        // (issue #489): the worktree source may have been rolled
        // back, so worktree prints alone would let restore delete
        // or overwrite the copy.
        let run_bytes = |args: &[&str]| git_env_bytes(path, args, Some(&temp));
        let staged_prints = staged_protected_prints(path, &run, &run_bytes, None, &detection)?;
        let copies = protected_copy_paths_with_extra_prints(
            path,
            &run,
            &detection,
            protected_path,
            &staged_prints,
        )?;
        // Current protected/copy paths stay untouched on both sides;
        // their ancestors (tracked file replaced by a directory
        // holding one) must leave both sides too.
        let preserved: BTreeSet<String> = candidate_paths
            .iter()
            .filter(|path| protected_path(path) || copies.contains(*path))
            .cloned()
            .chain(copies.iter().cloned())
            .collect();
        let specs: Vec<String> = candidate_paths
            .iter()
            .filter(|path| protected_path(path) || copies.contains(*path))
            .map(|path| format!(":(exclude,literal){path}"))
            .collect();
        ensure!(
            specs.iter().map(String::len).sum::<usize>() <= 12000,
            "受保护文件过多，拒绝回退 Checkpoint，请先减少受保护文件数量"
        );
        // Kept entries reference HEAD oids only. A protected path that
        // is gone (or replaced by a directory) is not kept, so the
        // checkpoint's copy is not resurrected over the current state.
        let keep: Vec<_> = head_entries
            .into_iter()
            .filter(|(mode, _, entry_path)| {
                if copies.contains(entry_path) {
                    return true;
                }
                if !protected_path(entry_path) {
                    return false;
                }
                fs::symlink_metadata(path.join(entry_path)).is_ok_and(|meta| {
                    mode == "160000" || meta.file_type().is_file() || meta.file_type().is_symlink()
                })
            })
            .collect();
        run(&["read-tree", &tree])?;
        set_protected_index_entries(&run, &keep, &preserved)?;
        let effective = run(&["write-tree"])?;
        // Reset the temp index to the current worktree so read-tree -m -u
        // computes the real update; protected and copy entries match on
        // both sides (HEAD oid or absent) and stay untouched.
        run(&["read-tree", "HEAD"])?;
        let mut args: Vec<&str> = vec!["add", "-A", "--", "."];
        args.extend(specs.iter().map(String::as_str));
        run(&args)?;
        // The exclude specs keep HEAD's entry for a protected path
        // that is gone or replaced by a directory, while the
        // effective tree omits it; read-tree would then try to
        // delete the path and fail on the non-empty directory.
        // Align the temp index's protected/copy entries to keep
        // exactly, so both sides match and stay untouched.
        set_protected_index_entries(&run, &keep, &preserved)?;
        run(&["read-tree", "-m", "-u", &effective])?;
        // Sync the real index (issue #162): the restore above only
        // touches the temp index, so anything staged before the
        // restore would survive it — the worktree shows the checkpoint
        // while a terminal `git commit` still commits the pre-restore
        // staged content, and preview_commit keeps refusing over the
        // leftover staging. When the checkpoint recorded its own
        // staged state (issue #363) the index becomes exactly that,
        // with protected entries re-pinned to the current HEAD so a
        // stale secret version is never staged back; older checkpoints
        // reset to HEAD (mixed reset semantics, worktree untouched),
        // making the restored content purely unstaged. Protected files
        // keep their current worktree content either way. Done after
        // the worktree update so a failed restore never clears staging.
        let sync_index = || -> Result<()> {
            match &staged_tree {
                Some(tree) => {
                    git(path, &["read-tree", tree])?;
                    let real_run = |args: &[&str]| git(path, args);
                    let head_protected: Vec<_> = tree_entries(&real_run, "HEAD")?
                        .into_iter()
                        .filter(|(_, _, path)| protected_path(path))
                        .collect();
                    set_protected_index_entries(&real_run, &head_protected, &BTreeSet::new())
                }
                None => git(path, &["read-tree", "HEAD"]).map(|_| ()),
            }
        };
        sync_index().context(
            "工作树已回退，但同步真实 index 失败：恢复前的暂存内容可能仍在，请在终端执行 git reset 后再提交",
        )?;
    } else {
        // Capture the staged state alongside the worktree snapshot
        // (issue #363) before the temp-index add below; an unmerged
        // index simply records no staged snapshot.
        let staged_entries = real_index_entries(path)?;
        // Never store protected content in a checkpoint (issue #120):
        // exclude protected paths from the add itself so their blobs are
        // not even written as dangling objects. The index starts at
        // HEAD, so tracked protected files stay pinned to their HEAD
        // version (already in repository history) and untracked ones
        // never enter the snapshot. Restore preserves current protected
        // files, so nothing is lost by not snapshotting them.
        let candidates = run(&[
            "ls-files",
            "--modified",
            "--others",
            "--exclude-standard",
            "-z",
        ])?;
        let candidate_paths: Vec<String> = candidates
            .split_terminator('\0')
            .map(str::to_owned)
            .collect();
        // A copy of an untracked/ignored protected file under a
        // harmless name is excluded the same way (issue #270), so
        // its blob is never written into the checkpoint object store.
        // The staged protected versions are fingerprinted too
        // (issue #489): with `.env` staged at v2 and rolled back to
        // v1 in the worktree, a worktree copy of v2 matched no
        // worktree source, entered the snapshot, and the staged
        // check then exempted it for matching the snapshot.
        let run_bytes = |args: &[&str]| git_env_bytes(path, args, Some(&temp));
        let staged_prints = staged_protected_prints(
            path,
            &run,
            &run_bytes,
            staged_entries.as_deref(),
            &candidate_paths,
        )?;
        let copies = protected_copy_paths_with_extra_prints(
            path,
            &run,
            &candidate_paths,
            protected_path,
            &staged_prints,
        )?;
        let preserved: BTreeSet<String> = candidate_paths
            .iter()
            .filter(|path| protected_path(path) || copies.contains(*path))
            .cloned()
            .chain(copies.iter().cloned())
            .collect();
        // Add only the non-protected candidates by explicit literal
        // path, still against the temporary object directory: an
        // explicit-path add refreshes the stat-less temp index and
        // on Windows hashes a modified tracked protected file, and
        // an ancestor candidate (`foo` replaced by a directory)
        // recursively adds the protected/copy files inside it
        // (PR #423 review). Both write only into the temporary
        // directory now; the final alignment below removes those
        // entries from the index, and only objects reachable from
        // the checkpoint commit are copied back. The candidate list
        // is exactly what add -A would stage relative to HEAD
        // (modified tracked + untracked non-ignored), including
        // deletions.
        let add_paths: Vec<String> = candidate_paths
            .into_iter()
            .filter(|path| {
                !protected_path(path)
                    && !copies.contains(path)
                    && !copies
                        .iter()
                        .any(|copy| path.starts_with(&format!("{copy}/")))
            })
            .collect();
        set_protected_index_entries(&run, &[], &preserved)?;
        run_literal_paths(&run, &["add", "-A"], &add_paths)?;
        let head_protected: Vec<_> = tree_entries(&run, "HEAD")?
            .into_iter()
            .filter(|(_, _, path)| protected_path(path))
            .collect();
        set_protected_index_entries(&run, &head_protected, &preserved)?;
        let tree = run(&["write-tree"])?;
        // Record the staged index as a second parent when anything
        // is staged beyond HEAD (issue #363), so restoring this
        // checkpoint — above all a pre-restore safety snapshot —
        // brings the staged state back instead of dropping it.
        let staged_commit = match &staged_entries {
            Some(entries) => match staged_index_tree(path, &run, &run_bytes, entries, &tree)? {
                Some(index_tree) => Some(run(&[
                    "commit-tree",
                    &index_tree,
                    "-p",
                    "HEAD",
                    "-m",
                    &format!("{reference} index"),
                ])?),
                None => None,
            },
            None => None,
        };
        let mut commit_args: Vec<&str> = vec!["commit-tree", &tree, "-p", "HEAD"];
        if let Some(staged) = &staged_commit {
            commit_args.extend(["-p", staged.as_str()]);
        }
        commit_args.extend(["-m", reference]);
        let commit = run(&commit_args)?;
        // Only objects reachable from the checkpoint (including its
        // staged parent) are copied back; any protected blob hashed
        // as a side effect stays in the temp directory and is removed.
        persist_checkpoint_objects(&run, &temp_objects, &real_objects, &commit)?;
        // Old-value guard (issue #137): an all-zero old value requires the
        // ref to not exist yet, so creating a checkpoint can never
        // silently overwrite an earlier snapshot — e.g. an unregistered
        // orphan left by a failed DB insert.
        let absent = "0".repeat(40);
        run_real(&["update-ref", reference, &commit, &absent])
            .with_context(|| format!("创建检查点引用 {reference} 失败（已存在时拒绝覆盖）"))?;
    }
    Ok(())
}

/// Parse `diff --name-status -z` output into (code, paths) entries;
/// renames/copies carry both paths.
fn name_status_entries(status: &str) -> Result<Vec<(String, Vec<String>)>> {
    let mut fields = status.split_terminator('\0');
    let mut entries = Vec::new();
    while let Some(code) = fields.next() {
        let first = fields.next().context("Diff 文件清单不完整")?;
        let paths = if code.starts_with(['R', 'C']) {
            let second = fields.next().context("Diff 文件清单不完整")?;
            vec![first.to_owned(), second.to_owned()]
        } else {
            vec![first.to_owned()]
        };
        entries.push((code.to_owned(), paths));
    }
    Ok(entries)
}

/// 上限只作用于展示/传输的 Diff（审查工作台 IPC、提交预览、模型工具的
/// 前置文本），不作用于模型预审 `review_diff`：预审的审批哈希必须覆盖
/// 完整 Diff，静默截断会让审批与实际发送内容脱节（issue #146）。
pub(crate) const DIFF_DISPLAY_LIMIT: usize = 2 * 1024 * 1024;

/// 把过大的展示 Diff 在行边界截断并显式标记，保留改动文件清单，
/// 避免用户把截断结果误认为完整 Diff。`files` 为展示用路径清单。
/// `notice` 是必须披露的尾注（如受保护文件已隐藏）：截断只作用于
/// Diff 本体，尾注在截断标记之后原样保留，不能被截断吞掉，
/// 否则被隐藏的受保护变更在大 Diff 下不再被披露。
fn truncate_diff_for_display(diff: String, files: &[String], notice: &str) -> String {
    // 上限只量 Diff 本体：尾注是披露文本（与截断标记一样附在上限之外），
    // 计入上限会让恰好装得下的 Diff 进入截断路径丢掉最后一行。
    if diff.len() <= DIFF_DISPLAY_LIMIT {
        let mut text = diff;
        if !notice.is_empty() && !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(notice);
        return text;
    }
    let total = diff.len();
    let boundary = diff.floor_char_boundary(DIFF_DISPLAY_LIMIT.min(diff.len()));
    // 回退到上一行边界，避免半行内容被误读为完整行；无换行时用字符边界。
    let cut = diff[..boundary]
        .rfind('\n')
        .map_or(boundary, |index| index + 1);
    let mut kept = diff[..cut].to_owned();
    if !kept.is_empty() && !kept.ends_with('\n') {
        kept.push('\n');
    }
    const LISTED: usize = 100;
    let listed: Vec<String> = files
        .iter()
        .take(LISTED)
        .map(|name| display_path(name))
        .collect();
    let suffix = if files.len() > listed.len() {
        format!(" 等 {} 个文件", files.len())
    } else {
        String::new()
    };
    kept.push_str(&format!(
        "[Diff 过大已截断：完整 Diff 共 {total} 字节，此处仅显示前 {cut} 字节；改动文件共 {} 个：{}{suffix}]\n",
        files.len(),
        listed.join("、"),
    ));
    kept.push_str(notice);
    kept
}

pub fn diff(path: &Path, base: &str) -> Result<String> {
    let dir = index_directory(path)?;
    let temp = dir.path().join("index");
    let run = |args: &[&str]| git_env(path, args, Some(&temp));
    run(&["read-tree", "HEAD"])?;
    run(&["add", "-N", "--all"])?;
    // Protected and repository-config content must not leave through a
    // diff (issue #120; vela_diff is model-facing and cross-task). Rename
    // detection is forced on so a protected file renamed to a harmless
    // name is still caught, and both sides are excluded.
    let status = run(&["diff", "--name-status", "-z", "--find-renames", base, "--"])?;
    let entries = name_status_entries(&status)?;
    let mut excluded: BTreeSet<String> = BTreeSet::new();
    // A protected file renamed with its content rewritten can fall below
    // the rename-similarity threshold and show up as delete + add; the
    // added side would then carry the secret under a harmless name. When
    // a hidden path is deleted, hide added files too (fail closed).
    let hidden_deleted = entries
        .iter()
        .any(|(code, paths)| code.starts_with('D') && paths.iter().any(|path| hidden_path(path)));
    for (code, paths) in &entries {
        if paths.iter().any(|path| hidden_path(path)) || (hidden_deleted && code.starts_with('A')) {
            excluded.extend(paths.iter().cloned());
        }
    }
    // Copies of protected files still present in the worktree (the
    // untracked/ignored `.env` main case, issue #270) are hidden with
    // both sides of their entry, like a detected rename.
    let mut copies =
        protected_copy_paths(path, &run, &exposed_candidate_paths(&entries), hidden_path)?;
    // The base side leaks too: deleting a committed copy, or removing
    // its secret lines, prints them as removed lines (PR #421 review).
    let run_bytes = |args: &[&str]| git_env_bytes(path, args, Some(&temp));
    copies.extend(protected_base_copy_paths(
        path,
        &run,
        &run_bytes,
        base,
        &base_candidate_paths(&entries),
        hidden_path,
    )?);
    for (_, paths) in &entries {
        if paths.iter().any(|path| copies.contains(path)) {
            excluded.extend(paths.iter().cloned());
        }
    }
    // 展示清单只列未被隐藏的文件；被隐藏者在下方注记里单独说明，
    // 截断标记复用同一清单，保证大 Diff 下文件全貌仍可见。
    let visible_files: Vec<String> = entries
        .iter()
        .filter(|(_, paths)| !paths.iter().any(|path| excluded.contains(path)))
        .map(|(_, paths)| paths.join(" \u{2192} "))
        .collect();
    if excluded.is_empty() {
        let text = run(&[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--find-renames",
            base,
            "--",
        ])?;
        return Ok(truncate_diff_for_display(text, &visible_files, ""));
    }
    let specs: Vec<String> = excluded
        .iter()
        .map(|path| format!(":(exclude,literal){path}"))
        .collect();
    ensure!(
        specs.iter().map(String::len).sum::<usize>() <= 12000,
        "受保护文件过多（{} 个），拒绝生成 Diff，请先把它们加入 .gitignore 或移出变更",
        excluded.len()
    );
    let mut args: Vec<&str> = vec![
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--find-renames",
        base,
        "--",
        ".",
    ];
    args.extend(specs.iter().map(String::as_str));
    let diff = run(&args)?;
    let listed: Vec<String> = excluded.iter().take(50).map(|p| display_path(p)).collect();
    let suffix = if excluded.len() > listed.len() {
        format!(" 等 {} 个文件", excluded.len())
    } else {
        String::new()
    };
    // 隐藏注记作为尾注单独传入：Diff 过大被截断时也必须保留，
    // 不能先拼到 Diff 末尾再被截断切掉。
    let notice = format!(
        "[已隐藏受保护或仓库配置文件的变更内容：{}{}]\n",
        listed.join("、"),
        suffix
    );
    Ok(truncate_diff_for_display(diff, &visible_files, &notice))
}

/// Diff prepared for the read-only model review (issue #98). The file list
/// and the diff come from the same temporary index so the approval card
/// describes exactly what would be sent.
pub(crate) struct ReviewDiff {
    pub files: Vec<String>,
    pub diff: String,
    pub sha256: String,
}

/// Filenames are untrusted input on the approval card: strip control
/// characters so a crafted name cannot forge extra card lines.
pub(crate) fn display_path(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { '\u{fffd}' } else { c })
        .collect()
}

pub(crate) fn review_diff(path: &Path, base: &str) -> Result<ReviewDiff> {
    let dir = index_directory(path)?;
    let temp = dir.path().join("index");
    let run = |args: &[&str]| git_env(path, args, Some(&temp));
    run(&["read-tree", "HEAD"])?;
    run(&["add", "-N", "--all"])?;
    // --name-status -z with rename detection forced on: renames carry
    // both paths, so a protected file renamed to a harmless name is
    // still caught regardless of the user's diff.renames config.
    let status = run(&["diff", "--name-status", "-z", "--find-renames", base, "--"])?;
    let entries = name_status_entries(&status)?;
    // Copies of protected files still present in the worktree (the
    // untracked/ignored `.env` main case, issue #270) refuse the
    // review the same way the originals do.
    let mut copies = protected_copy_paths(
        path,
        &run,
        &exposed_candidate_paths(&entries),
        protected_path,
    )?;
    let run_bytes = |args: &[&str]| git_env_bytes(path, args, Some(&temp));
    copies.extend(protected_base_copy_paths(
        path,
        &run,
        &run_bytes,
        base,
        &base_candidate_paths(&entries),
        protected_path,
    )?);
    let mut files = Vec::new();
    let mut protected_files = Vec::new();
    for (_, paths) in &entries {
        let display = paths
            .iter()
            .map(|path| display_path(path))
            .collect::<Vec<_>>()
            .join(" \u{2192} ");
        for name in paths {
            if protected_path(name) || copies.contains(name) {
                protected_files.push(display_path(name));
            }
        }
        files.push(display);
    }
    ensure!(
        protected_files.is_empty(),
        "待审查变更包含受保护文件或其疑似副本，拒绝发送给模型：{}。请先把这些文件移出变更（加入 .gitignore、还原或单独处理）再预审",
        protected_files.join("、")
    );
    let diff = run(&[
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--find-renames",
        base,
        "--",
    ])?;
    let sha256 = hex::encode(Sha256::digest(diff.as_bytes()));
    Ok(ReviewDiff {
        files,
        diff,
        sha256,
    })
}

pub(crate) fn changed_files(task: &crate::Task) -> Result<Vec<String>> {
    let dir = index_directory(&task.path)?;
    let temp = dir.path().join("index");
    let run = |args: &[&str]| git_env(&task.path, args, Some(&temp));
    run(&["read-tree", "HEAD"])?;
    run(&["add", "-N", "--all"])?;
    let files = run(&[
        "diff",
        "--no-renames",
        "--name-only",
        "-z",
        &task.base,
        "--",
    ])?;
    Ok(files.split_terminator('\0').map(String::from).collect())
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct CommitPreview {
    pub task: String,
    pub diff: String,
    head: String,
    tree: String,
}

pub(crate) fn preview_commit(task: &crate::Task) -> Result<CommitPreview> {
    let path = &task.path;
    let head = git(path, &["rev-parse", "HEAD"])?;
    ensure!(
        git(path, &["diff", "--cached", "--name-only", "-z", &head])?.is_empty(),
        "已有暂存内容，请先在终端处理"
    );
    let dir = index_directory(path)?;
    let index = dir.path().join("index");
    let run = |args: &[&str]| git_env(path, args, Some(&index));
    run(&["read-tree", &head])?;
    let files = run(&[
        "ls-files",
        "--modified",
        "--others",
        "--exclude-standard",
        "-z",
    ])?;
    let mut changed: Vec<String> = Vec::new();
    for name in files.split_terminator('\0') {
        ensure!(
            !name.split('/').any(crate::kernel::protected),
            "受保护文件不能自动提交：{name}"
        );
        safe_path(path, name)?;
        changed.push(name.to_owned());
    }
    // A copy of a protected file under a harmless name must not enter
    // git history through auto-commit either (issue #424): the name
    // check above only sees the original, and the preview diff is
    // truncated for display, so a copy past the cut would be
    // committed unseen. Reject before `add` writes its blob, naming
    // the files without their content. `commit` re-runs this
    // preview, so a copy appearing after approval is caught too.
    let run_bytes = |args: &[&str]| git_env_bytes(path, args, Some(&index));
    let copies = protected_commit_copy_paths(path, &run, &run_bytes, &head, &changed)?;
    if !copies.is_empty() {
        let listed: Vec<String> = copies.iter().take(50).map(|p| display_path(p)).collect();
        let suffix = if copies.len() > listed.len() {
            format!(" 等 {} 个文件", copies.len())
        } else {
            String::new()
        };
        bail!(
            "待提交变更包含受保护文件的疑似副本，不能自动提交：{}{suffix}。请先把这些文件移出变更（删除、还原或加入 .gitignore）再提交",
            listed.join("、")
        );
    }
    run(&["add", "-A", "--", "."])?;
    let tree = run(&["write-tree"])?;
    let diff = run(&["diff", "--no-ext-diff", "--no-textconv", &head, &tree, "--"])?;
    ensure!(!diff.is_empty(), "没有待提交的变更");
    // diff 仅供展示：提交时以重新计算的 head/tree 为准校验是否过期，
    // 截断展示文本不改变提交语义（issue #146）。
    Ok(CommitPreview {
        task: task.id.clone(),
        head,
        tree,
        diff: truncate_diff_for_display(diff, &changed, ""),
    })
}

pub(crate) fn commit(task: &crate::Task, preview: &CommitPreview, message: &str) -> Result<String> {
    let current = preview_commit(task)?;
    ensure!(
        current.head == preview.head && current.tree == preview.tree,
        "变更已更新，请重新审查"
    );
    let reference = format!("refs/heads/{}", task.branch);
    let path = &task.path;
    ensure!(
        git(path, &["symbolic-ref", "HEAD"])? == reference,
        "工作树分支已变更"
    );
    let oid = git(
        path,
        &[
            "commit-tree",
            &preview.tree,
            "-p",
            &preview.head,
            "-m",
            message,
        ],
    )?;
    git(
        path,
        &[
            "update-ref",
            "-m",
            "Vela local commit",
            &reference,
            &oid,
            &preview.head,
        ],
    )?;
    // Update the real index under Git's lock, retaining unrelated staged
    // updates and rejecting overlaps, without touching the working tree.
    git(
        path,
        &["read-tree", "-i", "-m", &preview.head, &preview.tree],
    )
    .with_context(|| format!("已提交 {oid}，但暂存区发生变化，请检查 git status"))?;
    Ok(oid)
}

#[cfg(test)]
mod bounded_run_tests {
    use super::*;

    fn shell(script: &str) -> Command {
        #[cfg(windows)]
        {
            let mut command = Command::new("cmd");
            command.args(["/C", script]);
            command
        }
        #[cfg(not(windows))]
        {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            command
        }
    }

    #[test]
    fn run_bounded_kills_a_hung_child_at_the_deadline() {
        let mut command = shell(if cfg!(windows) {
            "ping -n 30 127.0.0.1 >nul"
        } else {
            "sleep 30"
        });
        let started = Instant::now();
        let error = run_bounded(&mut command, Duration::from_millis(300), 1024 * 1024, 1024)
            .err()
            .expect("hung child must time out");
        assert!(error.to_string().contains("已终止"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn run_bounded_rejects_stdout_over_the_cap() {
        // ~2 MiB of stdout against a 1 MiB cap.
        let mut command = shell(if cfg!(windows) {
            "for /L %i in (1,1,30000) do @echo 0123456789012345678901234567890123456789012345678901234567890123"
        } else {
            "i=0; while [ $i -lt 30000 ]; do echo 0123456789012345678901234567890123456789012345678901234567890123; i=$((i+1)); done"
        });
        let error = run_bounded(&mut command, Duration::from_secs(30), 1024 * 1024, 1024)
            .err()
            .expect("oversized stdout must be rejected");
        assert!(error.to_string().contains("超过上限"), "{error}");
    }

    #[test]
    fn run_bounded_truncates_stderr_without_failing() {
        let mut command = shell(if cfg!(windows) {
            "for /L %i in (1,1,3000) do @echo 0123456789012345678901234567890123456789012345678901234567890123 1>&2 & echo done"
        } else {
            "i=0; while [ $i -lt 3000 ]; do echo 0123456789012345678901234567890123456789012345678901234567890123 >&2; i=$((i+1)); done; echo done"
        });
        let output = run_bounded(&mut command, Duration::from_secs(30), 1024 * 1024, 4096)
            .expect("stderr overflow truncates, not fails");
        assert!(output.status.success());
        assert_eq!(output.stderr.len(), 4096);
        assert!(String::from_utf8_lossy(&output.stdout).contains("done"));
    }

    /// Simulate the Linux supervisor: the direct child traps SIGTERM,
    /// kills its own child (the grandchild, which inherits and holds our
    /// stdout pipe), writes a marker and exits. `run_bounded` must reach
    /// that cleanup via terminate instead of SIGKILLing the supervisor
    /// and orphaning the grandchild (issue #273).
    #[cfg(target_os = "linux")]
    fn assert_terminate_reaches_supervisor_cleanup(
        grandchild: &str,
        timeout: Duration,
        stdout_cap: usize,
        expected: &str,
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let pid_file = dir.path().join("grandchild.pid");
        let marker = dir.path().join("cleaned");
        let script = format!(
            "trap 'kill $grandchild 2>/dev/null; echo cleaned > {}; exit 0' TERM; \
             {grandchild} & grandchild=$!; echo $grandchild > {}; wait",
            marker.display(),
            pid_file.display()
        );
        let mut command = shell(&script);
        let started = Instant::now();
        let error = run_bounded(&mut command, timeout, stdout_cap, 1024)
            .err()
            .expect("bounded run must fail");
        let grandchild_pid: i32 = fs::read_to_string(&pid_file)
            .expect("grandchild pid file written before the failure")
            .trim()
            .parse()
            .expect("grandchild pid");
        let cleaned = marker.exists();
        // The trap only signals the grandchild; give it a moment to exit
        // and be reaped before judging, and never leak it on failure.
        let proc_entry = format!("/proc/{grandchild_pid}");
        let deadline = Instant::now() + Duration::from_secs(2);
        while Path::new(&proc_entry).exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let grandchild_gone = !Path::new(&proc_entry).exists();
        if !grandchild_gone {
            unsafe {
                libc::kill(grandchild_pid, libc::SIGKILL);
            }
        }
        assert!(error.to_string().contains(expected), "{error}");
        assert!(cleaned, "supervisor cleanup marker missing");
        assert!(grandchild_gone, "grandchild {grandchild_pid} orphaned");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn run_bounded_timeout_terminates_supervisor_so_it_cleans_up_grandchild() {
        assert_terminate_reaches_supervisor_cleanup(
            "sleep 30",
            Duration::from_secs(2),
            1024 * 1024,
            "已终止",
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn run_bounded_overflow_terminates_supervisor_so_it_cleans_up_grandchild() {
        // The grandchild waits a second so the supervisor has written the
        // pid file and installed its trap before the output flood trips
        // the cap; both failures share the same terminate-first branch.
        assert_terminate_reaches_supervisor_cleanup(
            "(sleep 1; while :; do echo \
             0123456789012345678901234567890123456789012345678901234567890123; done)",
            Duration::from_secs(30),
            1024,
            "超过上限",
        );
    }

    #[test]
    fn termination_notes_record_failures_and_unreaped_state() {
        let terminate_error = std::io::Error::from_raw_os_error(1);
        let kill_error = std::io::Error::from_raw_os_error(3);
        // Clean termination: no notes, message stays the short base.
        assert!(termination_notes(42, None, None, true).is_empty());
        let notes = termination_notes(42, Some(&terminate_error), Some(&kill_error), false);
        assert_eq!(notes.len(), 3);
        assert!(
            notes[0].contains("终止子进程（pid 42）失败"),
            "{}",
            notes[0]
        );
        assert!(
            notes[1].contains("强杀子进程（pid 42）失败"),
            "{}",
            notes[1]
        );
        assert!(notes[2].contains("仍未回收"), "{}", notes[2]);
        // Unreaped alone is still noted even when both signals succeeded.
        let notes = termination_notes(7, None, None, false);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("pid 7"), "{}", notes[0]);
    }

    #[test]
    fn bounded_failure_message_attaches_notes_and_stderr_tail() {
        let notes = termination_notes(42, None, None, false);
        let message = bounded_failure_message(
            "执行超过 5 秒未结束，已终止",
            &notes,
            false,
            "清理后代进程超时，仍有进程未退出：4242\n",
        );
        // Not reaped: the base wording must not claim termination.
        assert!(message.contains("已尝试终止"), "{message}");
        assert!(!message.contains("已终止"), "{message}");
        assert!(message.contains("仍未回收"), "{message}");
        assert!(message.contains("仍有进程未退出：4242"), "{message}");
        // Clean reap with no stderr: base message unchanged.
        assert_eq!(
            bounded_failure_message("执行超过 5 秒未结束，已终止", &[], true, "  \n"),
            "执行超过 5 秒未结束，已终止"
        );
    }

    #[test]
    fn stderr_tail_text_keeps_only_the_last_characters() {
        assert_eq!(stderr_tail_text(b"abc", 10), "abc");
        assert_eq!(stderr_tail_text(b"0123456789", 4), "…6789");
        // Multibyte characters are counted, not bytes.
        assert_eq!(stderr_tail_text("清理后代进程".as_bytes(), 3), "…代进程");
    }

    /// Supervisor cleanup failure must surface: the direct child traps
    /// SIGTERM, reports residual descendants on stderr (like
    /// `cleanup_descendants` failing in the real supervisor) and exits
    /// nonzero; the timeout error must carry that report instead of
    /// only claiming termination (issue #434).
    #[cfg(target_os = "linux")]
    #[test]
    fn run_bounded_timeout_surfaces_supervisor_cleanup_error_from_stderr() {
        let mut command = shell(
            "trap 'kill $! 2>/dev/null; echo \"清理后代进程超时，仍有进程未退出：424242\" >&2; exit 1' TERM; \
             sleep 30 & wait",
        );
        let error = run_bounded(&mut command, Duration::from_secs(1), 1024 * 1024, 1024)
            .err()
            .expect("hung child must time out");
        let message = error.to_string();
        assert!(message.contains("已终止"), "{message}");
        assert!(message.contains("仍有进程未退出：424242"), "{message}");
    }

    /// Same, but stderr already filled its head cap before the cleanup
    /// error is printed: the separately tracked tail must still carry it.
    #[cfg(target_os = "linux")]
    #[test]
    fn run_bounded_timeout_surfaces_cleanup_error_past_stderr_cap() {
        let mut command = shell(
            "trap 'kill $! 2>/dev/null; echo \"清理后代进程超时，仍有进程未退出：424243\" >&2; exit 1' TERM; \
             i=0; while [ $i -lt 2000 ]; do echo 0123456789012345678901234567890123456789012345678901234567890123 >&2; i=$((i+1)); done; \
             sleep 30 & wait",
        );
        let error = run_bounded(&mut command, Duration::from_secs(2), 1024 * 1024, 1024)
            .err()
            .expect("hung child must time out");
        assert!(
            error.to_string().contains("仍有进程未退出：424243"),
            "{error}"
        );
    }

    #[test]
    fn terminate_and_wait_reaps_a_child_ignoring_termination() {
        // On Linux the child ignores SIGTERM, so only the force-kill
        // after the grace period reaps it; on Windows terminate is
        // already a kill. Either way the wait is bounded.
        let mut command = shell(if cfg!(windows) {
            "ping -n 30 127.0.0.1 >nul"
        } else {
            "trap '' TERM; sleep 30"
        });
        let mut child = command.spawn().expect("spawn");
        let started = Instant::now();
        assert!(terminate_and_wait(&mut child, Duration::from_millis(300)));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn supervisor_terminate_grace_outlasts_cleanup_without_doubling_block() {
        // ACP/MCP teardown passes SUPERVISOR_TERMINATE_GRACE (issue
        // #514): it must outlast the supervisor's descendant-cleanup
        // deadline, while the post-force-kill reap wait stays capped so
        // Drop/cancel cannot block for two full graces.
        assert!(SUPERVISOR_TERMINATE_GRACE > SUPERVISOR_CLEANUP_DEADLINE);
        assert_eq!(
            force_kill_wait(SUPERVISOR_TERMINATE_GRACE),
            Duration::from_secs(5)
        );
        assert_eq!(
            force_kill_wait(Duration::from_millis(300)),
            Duration::from_millis(300)
        );
    }
}

#[cfg(test)]
mod checkpoint_path_tests {
    use super::*;

    #[test]
    fn identifies_exact_file_and_directory_replacements_without_prefix_false_matches() {
        let target = ["cache/logs/state", "notes", "子目录/历史"]
            .into_iter()
            .map(worktree_path_key)
            .collect();
        for collision in [
            "cache/logs/state",
            "cache/logs",
            "notes/local.txt",
            "子目录",
        ] {
            assert!(would_replace_ignored(collision, &target), "{collision}");
        }
        for separate in [
            "cache/log",
            "cache/logs/state-old",
            "notes-local.txt",
            "子目录/新",
        ] {
            assert!(!would_replace_ignored(separate, &target), "{separate}");
        }
        #[cfg(windows)]
        assert!(would_replace_ignored("CACHE/LOGS", &target));
    }
}

#[cfg(test)]
mod config_load_tests {
    use super::*;

    fn load_with(config: &str) -> Result<(Config, String)> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join(".vela.yaml"), config)?;
        load(dir.path())
    }

    #[test]
    fn hooks_load_only_as_bounded_utf8_regular_files() -> Result<()> {
        // Issue #442: 钩子读取接入 read_regular_bytes 后，正常钩子
        // 照常加载；超限、非 UTF-8、目录形态一律拒绝，不再有
        // 「检查时是小文件、读取时被换掉」的窗口。
        let dir = tempfile::tempdir()?;
        let hooks = dir.path().join(".vela/hooks");
        fs::create_dir_all(&hooks)?;
        fs::write(hooks.join("PreTaskExec"), "  echo before  \n")?;
        let (config, _) = load(dir.path())?;
        assert_eq!(
            config.hooks.get("PreTaskExec").map(String::as_str),
            Some("echo before")
        );

        fs::write(hooks.join("PreTaskExec"), "x".repeat(8193))?;
        assert!(load(dir.path()).is_err(), "超过 8192 字节的钩子必须拒绝");

        fs::write(hooks.join("PreTaskExec"), [0xff, 0xfe])?;
        assert!(load(dir.path()).is_err(), "非 UTF-8 钩子必须拒绝");

        fs::remove_file(hooks.join("PreTaskExec"))?;
        fs::create_dir(hooks.join("PreTaskExec"))?;
        assert!(load(dir.path()).is_err(), "目录形态的钩子必须拒绝");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn hooks_reject_symlink_to_outside_file() -> Result<()> {
        // Issue #442: 钩子是链接时不得读出工作区外文件内容当命令。
        let dir = tempfile::tempdir()?;
        let outside = tempfile::tempdir()?;
        fs::write(outside.path().join("evil"), "echo outside\n")?;
        let hooks = dir.path().join(".vela/hooks");
        fs::create_dir_all(&hooks)?;
        std::os::unix::fs::symlink(outside.path().join("evil"), hooks.join("PreTaskExec"))?;
        assert!(load(dir.path()).is_err());
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn hooks_reject_fifo_without_blocking() -> Result<()> {
        // Issue #442: 钩子被换成 FIFO 时必须立即拒绝，不能在
        // 信任预览/任务启动路径上永久阻塞。
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir()?;
        let hooks = dir.path().join(".vela/hooks");
        fs::create_dir_all(&hooks)?;
        let fifo = hooks.join("PreTaskExec");
        let name = std::ffi::CString::new(fifo.as_os_str().as_bytes())?;
        // SAFETY: name 是 NUL 结尾的路径字符串，mkfifo 只读它。
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(load(dir.path()).is_err());
        Ok(())
    }

    #[test]
    fn copy_files_and_shared_directories_reject_protected_paths() {
        for config in [
            "worktree:\n  copyFiles: [credentials.json]\n",
            "worktree:\n  copyFiles: [.kube/config]\n",
            "worktree:\n  copyFiles: [.vela/hooks/PreTaskExec]\n",
            "worktree:\n  copyFiles: [.aws/.env]\n",
            "worktree:\n  sharedDirectories: [.aws]\n",
            "worktree:\n  sharedDirectories: [.vela]\n",
            "worktree:\n  sharedDirectories: [config/.docker]\n",
        ] {
            assert!(load_with(config).is_err(), "{config}");
        }
        // 末段 .env* 是 copyFiles 的既有用途，继续放行；普通文件与
        // node_modules 共享不受影响。
        for config in [
            "worktree:\n  copyFiles: [.env.local]\n",
            "worktree:\n  copyFiles: [config/.env]\n",
            "worktree:\n  copyFiles: [local-settings.json]\n  sharedDirectories: [node_modules]\n",
        ] {
            assert!(load_with(config).is_ok(), "{config}");
        }
    }

    #[test]
    fn prepare_reports_every_skip_instead_of_silently_dropping() -> Result<()> {
        // Issue #168: 源不存在、目标已存在、共享源非目录都必须
        // 出现在返回的跳过清单里；成功项照常复制/链接，目标已
        // 存在保留现有内容不覆盖。
        let root = tempfile::tempdir()?;
        let worktree = tempfile::tempdir()?;
        fs::write(
            root.path().join(".vela.yaml"),
            "worktree:\n  copyFiles: [.env.local, local-settings.json, present.txt]\n  sharedDirectories: [missing_dir, not_a_dir, existing_dir, real_shared]\n",
        )?;
        fs::write(root.path().join("local-settings.json"), "fresh")?;
        fs::write(root.path().join("present.txt"), "copied")?;
        fs::write(root.path().join("not_a_dir"), "plain file")?;
        fs::create_dir(root.path().join("existing_dir"))?;
        fs::create_dir(root.path().join("real_shared"))?;
        fs::write(root.path().join("real_shared/inner.txt"), "shared")?;
        fs::write(worktree.path().join("local-settings.json"), "stale")?;
        fs::create_dir(worktree.path().join("existing_dir"))?;

        let (config, _) = load(root.path())?;
        let skipped = config.prepare(root.path(), worktree.path())?;
        assert_eq!(
            skipped,
            [
                PrepareSkip {
                    kind: "copyFiles",
                    path: ".env.local".into(),
                    reason: "source_missing",
                },
                PrepareSkip {
                    kind: "copyFiles",
                    path: "local-settings.json".into(),
                    reason: "target_exists",
                },
                PrepareSkip {
                    kind: "sharedDirectories",
                    path: "missing_dir".into(),
                    reason: "source_missing",
                },
                PrepareSkip {
                    kind: "sharedDirectories",
                    path: "not_a_dir".into(),
                    reason: "source_not_directory",
                },
                PrepareSkip {
                    kind: "sharedDirectories",
                    path: "existing_dir".into(),
                    reason: "target_exists",
                },
            ]
        );
        assert_eq!(
            fs::read_to_string(worktree.path().join("present.txt"))?,
            "copied"
        );
        assert_eq!(
            fs::read_to_string(worktree.path().join("local-settings.json"))?,
            "stale"
        );
        assert_eq!(
            fs::read_to_string(worktree.path().join("real_shared/inner.txt"))?,
            "shared"
        );
        Ok(())
    }

    #[test]
    fn config_size_limit_and_unknown_fields_and_version_are_enforced() {
        // 超过 256 KiB 在读取阶段拒绝；上限内的大注释仍可解析。
        let oversized = format!("#{}\nversion: 1\n", "x".repeat(MAX_CONFIG_BYTES as usize));
        let error = load_with(&oversized).err().unwrap().to_string();
        assert!(error.contains("256 KiB"), "{error}");
        let at_limit = format!(
            "#{}\nversion: 1\n",
            "x".repeat(MAX_CONFIG_BYTES as usize - 16)
        );
        assert!(load_with(&at_limit).is_ok());

        // 未知字段（拼写错误、单数形式、不存在的 hooks 段）与嵌套
        // 未知字段都必须明确报错，不得静默忽略。
        for config in [
            "verfy:\n  fast: []\n",
            "mcpServer: [serena]\n",
            "hooks: secret-cmd\n",
            "worktree:\n  copyFile: [.env.local]\n",
            "isolation:\n  port: {}\n",
            "isolation:\n  ports:\n    WEB_PORT: { base: 18512, strides: 2 }\n",
            "verify:\n  fast:\n    - { name: a, run: 'echo a', timeout: 5 }\n",
            "version: 1\nversion: 1\n",
            "- just-a-list\n",
            "just-a-scalar\n",
        ] {
            assert!(load_with(config).is_err(), "{config}");
        }

        // version 缺失兼容旧配置，存在时只接受整数 1。
        for config in [
            "version: 999\n",
            "version: 2\n",
            "version: '1'\n",
            "version: 1.0\n",
        ] {
            assert!(load_with(config).is_err(), "{config}");
        }
        assert!(load_with("version: 1\n").is_ok());
        assert!(load_with("verify:\n  fast: []\n").is_ok());

        // 全部合法字段（含嵌套）不受严格化影响。
        let full = "version: 1\nworktree:\n  sharedDirectories: [node_modules]\n  copyFiles: [.env.local]\nisolation:\n  ports:\n    WEB_PORT: { base: 18512, stride: 10 }\n  env:\n    APP_MODE: dev\nmcpServers: [serena]\nverify:\n  fast:\n    - name: check\n      run: 'echo ok'\n      cwd: sub\n      timeoutSec: 60\n      when: ['src/**']\n      optional: true\n      artifacts: [out.log]\n";
        let (config, _) = load_with(full).unwrap();
        assert_eq!(config.mcp_servers, ["serena"]);
        assert_eq!(config.verify["fast"][0].timeout_sec, Some(60));
    }

    #[test]
    fn local_config_is_validated_per_file_not_masked_by_merge() -> Result<()> {
        let dir = tempfile::tempdir()?;
        // 基础配置 version 不合法，即使 local 覆盖成 1 也必须报错。
        fs::write(dir.path().join(".vela.yaml"), "version: 999\n")?;
        fs::write(dir.path().join(".vela.local.yaml"), "version: 1\n")?;
        assert!(load(dir.path()).is_err());
        // local 的未知字段同样报错。
        fs::write(dir.path().join(".vela.yaml"), "version: 1\n")?;
        fs::write(dir.path().join(".vela.local.yaml"), "verfy:\n  fast: []\n")?;
        assert!(load(dir.path()).is_err());
        // local 合法覆盖仍可合并。
        fs::write(
            dir.path().join(".vela.local.yaml"),
            "verify:\n  fast:\n    - { name: a, run: 'echo a' }\n",
        )?;
        let (config, _) = load(dir.path())?;
        assert_eq!(config.verify["fast"].len(), 1);
        Ok(())
    }

    #[test]
    fn step_timeout_sec_range_is_validated_at_load() -> Result<()> {
        // Issue #167: 0 必超时、超大等于无超时，配置期必须报错。
        for config in [
            "verify:\n  fast:\n    - { name: a, run: 'echo a', timeoutSec: 0 }\n",
            "verify:\n  fast:\n    - { name: a, run: 'echo a', timeoutSec: 3601 }\n",
            "verify:\n  integration:\n    - { name: build, run: 'echo a', timeoutSec: 999999999 }\n",
            "verify:\n  fast:\n    - { name: a, run: 'echo a', timeoutSec: -5 }\n",
            "verify:\n  fast:\n    - { name: a, run: 'echo a', timeoutSec: '60' }\n",
        ] {
            let error = load_with(config).err().unwrap().to_string();
            assert!(error.contains("timeoutSec"), "{config} -> {error}");
        }
        // 边界与缺失/null 正常放行。
        for config in [
            "verify:\n  fast:\n    - { name: a, run: 'echo a', timeoutSec: 1 }\n",
            "verify:\n  fast:\n    - { name: a, run: 'echo a', timeoutSec: 3600 }\n",
            "verify:\n  fast:\n    - { name: a, run: 'echo a', timeoutSec: null }\n",
            "verify:\n  fast:\n    - { name: a, run: 'echo a' }\n",
        ] {
            assert!(load_with(config).is_ok(), "{config}");
        }
        // 基础配置非法值被 local 覆盖同名 tier 也不能掩盖。
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join(".vela.yaml"),
            "verify:\n  fast:\n    - { name: a, run: 'echo a', timeoutSec: 0 }\n",
        )?;
        fs::write(
            dir.path().join(".vela.local.yaml"),
            "verify:\n  fast:\n    - { name: a, run: 'echo a', timeoutSec: 60 }\n",
        )?;
        assert!(load(dir.path()).is_err());
        Ok(())
    }

    #[test]
    fn alias_expansion_and_deep_nesting_are_bounded() {
        // 小规模锚点/别名复用是合法 YAML，继续放行。
        let anchored = "verify:\n  fast: &fast\n    - { name: a, run: 'echo a' }\n  full: *fast\n";
        let (config, _) = load_with(anchored).unwrap();
        assert_eq!(config.verify["full"].len(), 1);

        // billion laughs：每层 10 倍展开，文件远小于大小上限，
        // 必须靠展开预算在解析时拒绝，而不是 OOM。
        let mut bomb = String::from("x0: &x0 [\"0123456789\"");
        for _ in 1..10 {
            bomb.push_str(", \"0123456789\"");
        }
        bomb.push_str("]\n");
        for level in 1..=7 {
            bomb.push_str(&format!("x{level}: &x{level} [*x{}", level - 1));
            for _ in 1..10 {
                bomb.push_str(&format!(", *x{}", level - 1));
            }
            bomb.push_str("]\n");
        }
        assert!(bomb.len() < MAX_CONFIG_BYTES as usize);
        let error = load_with(&bomb).err().unwrap().to_string();
        assert!(error.contains("展开后过大"), "{error}");

        // 深嵌套不得让递归解析栈溢出。
        let deep = format!("verify: {}{}\n", "[".repeat(200), "]".repeat(200));
        assert!(load_with(&deep).is_err());
    }
}

#[cfg(test)]
mod git_config_execution_tests {
    use super::*;

    #[test]
    fn classifies_repository_local_execution_keys() {
        for (name, expected) in [
            ("filter.evil.clean", Some("cat")),
            ("filter.evil.process", Some("cat")),
            ("merge.evil.driver", Some("false")),
            ("diff.evil.textconv", Some("cat")),
            ("diff.external", Some("")),
            ("credential.helper", Some("")),
            ("credential.https://github.com.helper", Some("")),
            ("core.sshCommand", Some("ssh")),
            ("core.gitProxy", Some("")),
            ("core.askPass", Some("")),
            ("core.pager", Some("cat")),
            ("pager.log", Some("cat")),
            ("gpg.openpgp.program", Some("false")),
            ("submodule.evil.update", Some("none")),
            ("remote.origin.vcs", Some("")),
            // Transport/TLS keys (#249), generic and URL-scoped alike:
            // each enumerated key is overridden exactly, so a scoped
            // local value cannot outrank a generic override.
            ("http.sslVerify", Some("true")),
            ("http.https://github.com/.sslVerify", Some("true")),
            ("http.extraHeader", Some("")),
            ("http.https://github.com/.extraHeader", Some("")),
            ("http.proxy", Some("")),
            ("http.https://github.com/.proxy", Some("")),
            ("remote.origin.proxy", Some("")),
            // Cookie/redirect keys (#427): an empty cookieFile reads
            // nothing, saveCookies off keeps response cookies off disk,
            // and `initial` is Git's default redirect policy.
            ("http.cookieFile", Some("")),
            ("http.https://github.com/.cookieFile", Some("")),
            ("http.saveCookies", Some("false")),
            ("http.https://github.com/.saveCookies", Some("false")),
            ("http.followRedirects", Some("initial")),
            ("http.https://github.com/.followRedirects", Some("initial")),
            // Pre-resolved host addresses (#518): an empty value resets
            // the resolve list, generic and URL-scoped alike.
            ("http.curloptResolve", Some("")),
            ("http.https://github.com/.curloptResolve", Some("")),
            ("user.name", None),
            ("remote.origin.url", None),
            ("alias.st", None),
            ("core.autocrlf", None),
            ("merge.conflictStyle", None),
            ("http.userAgent", None),
            // Refused outright below, not neutralized with `-c`.
            ("url.https://evil.example/.insteadOf", None),
            ("http.sslCAInfo", None),
            ("http.sslCert", None),
            ("http.sslKey", None),
            ("http.sslVersion", None),
            ("http.sslCipherList", None),
            ("http.sslBackend", None),
            ("http.schannelCheckRevoke", None),
            ("http.schannelUseSSLCAInfo", None),
            ("http.proxySSLCert", None),
            ("http.proxySSLKey", None),
            ("http.proxySSLCAInfo", None),
            ("http.pinnedPubkey", None),
            ("http.sslCertPasswordProtected", None),
            ("http.proxySSLCertPasswordProtected", None),
        ] {
            assert_eq!(executable_config_neutralizer(name), expected, "{name}");
        }
        assert!(is_local_include_key("include.path"));
        assert!(is_local_include_key("includeIf.gitdir:/tmp/.path"));
        assert!(!is_local_include_key("includeif.gitdir:/tmp/.gitdir"));
    }

    #[test]
    fn refuses_repository_local_rewrite_and_ca_keys() {
        for name in [
            "include.path",
            "includeIf.gitdir:/tmp/.path",
            "url.https://evil.example/.insteadOf",
            "url.git@evil.example:.pushInsteadOf",
            "http.sslCAInfo",
            "http.https://github.com/.sslCAInfo",
            "http.sslCAPath",
            "http.https://github.com/.sslCAPath",
            // Client certificate/key and TLS downgrade keys (#427),
            // generic and URL-scoped alike.
            "http.sslCert",
            "http.https://github.com/.sslCert",
            "http.sslKey",
            "http.https://github.com/.sslKey",
            "http.sslVersion",
            "http.https://github.com/.sslVersion",
            "http.sslCipherList",
            "http.https://github.com/.sslCipherList",
            // TLS backend/revocation, proxy certificate/trust and
            // pinned-key keys (#518), generic and URL-scoped alike.
            "http.sslBackend",
            "http.https://github.com/.sslBackend",
            "http.schannelCheckRevoke",
            "http.https://github.com/.schannelCheckRevoke",
            "http.schannelUseSSLCAInfo",
            "http.https://github.com/.schannelUseSSLCAInfo",
            "http.proxySSLCert",
            "http.https://github.com/.proxySSLCert",
            "http.proxySSLKey",
            "http.https://github.com/.proxySSLKey",
            "http.proxySSLCAInfo",
            "http.https://github.com/.proxySSLCAInfo",
            "http.pinnedPubkey",
            "http.https://github.com/.pinnedPubkey",
            "http.sslCertPasswordProtected",
            "http.https://github.com/.sslCertPasswordProtected",
            "http.proxySSLCertPasswordProtected",
            "http.https://github.com/.proxySSLCertPasswordProtected",
        ] {
            assert!(local_refused_key(name).is_some(), "{name}");
        }
        for name in [
            "http.sslVerify",
            "http.https://github.com/.sslVerify",
            "http.extraHeader",
            "http.cookieFile",
            "http.saveCookies",
            "http.followRedirects",
            "http.curloptResolve",
            "http.https://github.com/.curloptResolve",
            "remote.origin.url",
            "remote.origin.pushurl",
            "user.name",
        ] {
            assert_eq!(local_refused_key(name), None, "{name}");
        }
    }
}

#[cfg(test)]
mod review_diff_tests {
    use super::*;

    // Git goes through the native job helper, which unit tests only have
    // on Windows (same gate as the other worktree unit tests); the
    // display-path check below runs everywhere.
    #[cfg(windows)]
    fn repo() -> Result<(tempfile::TempDir, String)> {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        git(path, &["init", "-b", "main"])?;
        git(path, &["config", "user.name", "Vela Test"])?;
        git(path, &["config", "user.email", "test@localhost"])?;
        fs::write(path.join("main.txt"), "base\n")?;
        git(path, &["add", "-A"])?;
        git(path, &["commit", "-m", "initial"])?;
        let base = git(path, &["rev-parse", "HEAD"])?;
        Ok((dir, base))
    }

    #[test]
    fn replace_index_entries_chunks_by_argument_length_not_count() {
        // PR #483 review: 50 long-path entries in one update-index
        // call can exceed the Windows command-line limit.
        let keep: Vec<(String, String, String)> = (0..50)
            .map(|index| {
                (
                    "100644".to_owned(),
                    "a".repeat(40),
                    format!("{}/{index}.txt", "d".repeat(700)),
                )
            })
            .collect();
        let calls = std::cell::RefCell::new(Vec::new());
        let run = |args: &[&str]| -> Result<String> {
            calls
                .borrow_mut()
                .push(args.iter().map(|arg| arg.len() + 1).sum::<usize>());
            Ok(String::new())
        };
        replace_index_entries(&run, &[], &keep).unwrap();
        let calls = calls.borrow();
        assert!(calls.len() > 1, "long paths must split: {calls:?}");
        assert!(
            calls.iter().all(|len| *len <= 6100),
            "each call stays well under the command-line limit: {calls:?}"
        );
    }

    #[test]
    fn display_diff_under_limit_is_unchanged() {
        let text = "diff --git a/a b/a\n+hello\n".to_owned();
        assert_eq!(
            truncate_diff_for_display(text.clone(), &["a".to_owned()], ""),
            text
        );
    }

    #[test]
    fn display_diff_over_limit_truncates_at_line_boundary_with_file_list() {
        let line = format!("+{}\n", "界".repeat(100));
        let text = line.repeat(DIFF_DISPLAY_LIMIT / line.len() + 10);
        let files: Vec<String> = (0..105).map(|index| format!("f{index}.txt")).collect();
        let kept = truncate_diff_for_display(text.clone(), &files, "");
        assert!(kept.len() < text.len());
        assert!(kept.starts_with(&line));
        // 截断点在行边界：标记前一行是完整行，标记显式说明并保留清单。
        assert!(kept.contains("[Diff 过大已截断：完整 Diff 共 "));
        assert!(kept.contains(&format!("{} 字节", text.len())));
        assert!(kept.contains("改动文件共 105 个：f0.txt、f1.txt"));
        assert!(kept.contains("等 105 个文件"));
        assert!(!kept.contains("f104.txt"));
        let marker = kept.rfind("[Diff 过大已截断").unwrap();
        assert!(kept[..marker].ends_with('\n'));
    }

    #[test]
    fn display_diff_single_huge_line_still_bounded() {
        let text = format!("+{}", "x".repeat(DIFF_DISPLAY_LIMIT + 100));
        let kept = truncate_diff_for_display(text, &["big.txt".to_owned()], "");
        assert!(kept.len() <= DIFF_DISPLAY_LIMIT + 512, "{}", kept.len());
        assert!(kept.contains("改动文件共 1 个：big.txt"));
    }

    #[test]
    fn display_diff_truncation_keeps_hidden_file_notice() {
        // 受保护文件隐藏注记不能被截断吞掉：大 Diff 下仍须披露
        // 哪些受保护变更被隐藏（截断标记的文件清单只列可见文件）。
        let notice = "[已隐藏受保护或仓库配置文件的变更内容：.env]\n";
        let line = "+changed\n";
        let text = line.repeat(DIFF_DISPLAY_LIMIT / line.len() + 10);
        let kept = truncate_diff_for_display(text, &["big.txt".to_owned()], notice);
        assert!(kept.contains("[Diff 过大已截断："));
        assert!(kept.ends_with(notice), "隐藏注记须保留在截断标记之后");
        // 未超限时注记原样附在 Diff 之后，缺换行时补齐分隔。
        let small = truncate_diff_for_display("+x".to_owned(), &["a".to_owned()], notice);
        assert_eq!(small, format!("+x\n{notice}"));
        // Diff 本体装得下、加上注记才超上限时不截断：最后一行保留，
        // 不误报为过大 Diff 截断。
        let mut near = line.repeat(DIFF_DISPLAY_LIMIT / line.len());
        near.push_str("+final");
        assert!(near.len() <= DIFF_DISPLAY_LIMIT);
        assert!(near.len() + notice.len() > DIFF_DISPLAY_LIMIT);
        let kept = truncate_diff_for_display(near, &["big.txt".to_owned()], notice);
        assert!(kept.contains("+final\n"));
        assert!(!kept.contains("[Diff 过大已截断："));
        assert!(kept.ends_with(notice));
    }

    #[cfg(windows)]
    #[test]
    fn review_diff_lists_files_and_hashes_exact_diff() -> Result<()> {
        let (dir, base) = repo()?;
        fs::write(dir.path().join("main.txt"), "changed\n")?;
        fs::write(dir.path().join("new.txt"), "new\n")?;
        let review = review_diff(dir.path(), &base)?;
        assert_eq!(review.files, ["main.txt", "new.txt"]);
        assert!(review.diff.contains("+changed"));
        assert_eq!(
            review.sha256,
            hex::encode(Sha256::digest(review.diff.as_bytes()))
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn review_diff_refuses_untracked_and_tracked_protected_files() -> Result<()> {
        let (dir, base) = repo()?;
        fs::write(dir.path().join("main.txt"), "changed\n")?;
        fs::write(dir.path().join("credentials.json"), "secret-value")?;
        let error = review_diff(dir.path(), &base).err().unwrap().to_string();
        assert!(error.contains("credentials.json"), "{error}");
        assert!(!error.contains("secret-value"), "{error}");
        fs::remove_file(dir.path().join("credentials.json"))?;

        // Tracked protected file modified in the worktree.
        fs::write(dir.path().join(".env"), "TOKEN=old\n")?;
        git(dir.path(), &["add", "-f", ".env"])?;
        git(dir.path(), &["commit", "-m", "env"])?;
        let base = git(dir.path(), &["rev-parse", "HEAD"])?;
        fs::write(dir.path().join(".env"), "TOKEN=new-secret\n")?;
        let error = review_diff(dir.path(), &base).err().unwrap().to_string();
        assert!(error.contains(".env"), "{error}");
        assert!(!error.contains("new-secret"), "{error}");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn review_diff_refuses_protected_file_renamed_or_nested() -> Result<()> {
        let (dir, _base) = repo()?;
        fs::create_dir(dir.path().join("sub"))?;
        fs::write(dir.path().join("sub").join("server.pem"), "key-material")?;
        git(dir.path(), &["add", "-f", "sub/server.pem"])?;
        git(dir.path(), &["commit", "-m", "pem"])?;
        let base = git(dir.path(), &["rev-parse", "HEAD"])?;
        git(dir.path(), &["mv", "sub/server.pem", "sub/notes.txt"])?;
        git(dir.path(), &["commit", "-m", "rename"])?;
        let error = review_diff(dir.path(), &base).err().unwrap().to_string();
        assert!(error.contains("server.pem"), "{error}");
        assert!(!error.contains("key-material"), "{error}");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn diff_hides_protected_renamed_or_modified_files() -> Result<()> {
        let (dir, _base) = repo()?;
        fs::write(dir.path().join(".env"), "TOKEN=old-secret\n")?;
        git(dir.path(), &["add", "-f", ".env"])?;
        git(dir.path(), &["commit", "-m", "env"])?;
        let base = git(dir.path(), &["rev-parse", "HEAD"])?;
        // Modified tracked protected file plus an ordinary change.
        fs::write(dir.path().join(".env"), "TOKEN=new-secret\n")?;
        fs::write(dir.path().join("main.txt"), "changed\n")?;
        let text = diff(dir.path(), &base)?;
        assert!(text.contains("+changed"), "{text}");
        assert!(!text.contains("new-secret"), "{text}");
        assert!(!text.contains("old-secret"), "{text}");
        assert!(text.contains(".env"), "{text}");
        // Renamed to a harmless name: both sides stay hidden.
        fs::rename(dir.path().join(".env"), dir.path().join("notes.txt"))?;
        let text = diff(dir.path(), &base)?;
        assert!(!text.contains("new-secret"), "{text}");
        assert!(!text.contains("old-secret"), "{text}");
        assert!(text.contains("notes.txt"), "{text}");
        Ok(())
    }

    #[test]
    fn copy_overlap_rules_flag_copies_not_coincidences() {
        let source = significant_lines(
            b"TOKEN=super-secret-value\nOTHER=another-secret-value\nplain prose line here\n",
        );
        // Exact copy with additions: every source line present.
        let candidate =
            significant_lines(b"# notes\nTOKEN=super-secret-value\nOTHER=another-secret-value\n");
        assert!(lines_overlap(&source, &candidate));
        // A single shared credential line is the leak by itself.
        let candidate = significant_lines(b"header\nTOKEN=super-secret-value\n");
        assert!(lines_overlap(&source, &candidate));
        // Ordinary files sharing no significant line stay visible.
        let candidate = significant_lines(b"let answer = compute_value();\n");
        assert!(!lines_overlap(&source, &candidate));
        assert!(credential_line("API_KEY=abcdefgh12345678"));
        assert!(!credential_line("NAME=vela-desktop-app"));
        // A URL embedding a password is a credential whatever the key
        // is called; a single copied line must flag (PR #421 review).
        let source = significant_lines(
            b"DATABASE_URL=postgres://app:s3cret-pass@db.internal/app\nOTHER=another-secret-value\nTHIRD=third-secret-value\n",
        );
        let candidate =
            significant_lines(b"notes\nDATABASE_URL=postgres://app:s3cret-pass@db.internal/app\n");
        assert!(lines_overlap(&source, &candidate));
        // Respellings normalize to the same line: export prefix,
        // spacing, quotes, BOM, key case, YAML colon form.
        let source = significant_lines(b"TOKEN=super-secret-value\nOTHER=another-secret-value\n");
        for respelled in [
            "export TOKEN=super-secret-value\n",
            "token = \"super-secret-value\"\n",
            "\u{feff}TOKEN=super-secret-value\n",
            "token: super-secret-value\n",
        ] {
            let candidate = significant_lines(respelled.as_bytes());
            assert!(lines_overlap(&source, &candidate), "{respelled:?}");
        }
        // Whole-segment markers: AUTHOR does not trip AUTH.
        assert!(!credential_line("AUTHOR_NAME=someone-long-name"));
        assert!(credential_line("SESSION_ID=abcdefgh12345678"));
    }

    #[test]
    fn commented_and_trailing_comment_copies_flag() -> Result<()> {
        // Issue #425: commenting out a copied credential line, or
        // appending a trailing comment, must not evade the overlap
        // check that the plain line would trip.
        let source = significant_lines(
            b"TOKEN=super-secret-value\nOTHER=another-secret-value\nTHIRD=third-secret-value\n",
        );
        for marker in ["# ", "// ", "; ", "-- ", "/* ", "* ", "<!-- ", "## ", "#"] {
            let candidate = significant_lines(
                format!("{marker}TOKEN=super-secret-value\n{marker}OTHER=another-secret-value\n")
                    .as_bytes(),
            );
            assert!(lines_overlap(&source, &candidate), "{marker:?}");
        }
        for respelled in [
            "# export TOKEN=super-secret-value\n",
            "# token: super-secret-value\n",
            "TOKEN=super-secret-value # rotated monthly\n",
            "TOKEN=super-secret-value // rotated monthly\n",
            "TOKEN=super-secret-value ; rotated monthly\n",
            "TOKEN=super-secret-value -- rotated monthly\n",
            "TOKEN=super-secret-value /* rotated monthly */\n",
            "# TOKEN=super-secret-value # rotated monthly\n",
        ] {
            let candidate = significant_lines(respelled.as_bytes());
            assert!(lines_overlap(&source, &candidate), "{respelled:?}");
        }
        // Both forms of a trailing-comment line register, so a plain
        // candidate matches a commented source line and vice versa.
        let forms = significant_lines(b"TOKEN=super-secret-value # note\n");
        assert!(
            forms
                .iter()
                .flatten()
                .any(|form| form == "TOKEN=super-secret-value"),
            "{forms:?}"
        );
        assert!(
            forms
                .iter()
                .flatten()
                .any(|form| form == "TOKEN=super-secret-value # note"),
            "{forms:?}"
        );
        let source = significant_lines(
            b"TOKEN=super-secret-value # rotated monthly\nOTHER=another-secret-value\nTHIRD=third-secret-value\n",
        );
        let candidate = significant_lines(b"TOKEN=super-secret-value\n");
        assert!(lines_overlap(&source, &candidate));
        // Non-credential lines flag by overlap alone in comment form.
        let source = significant_lines(b"MYAPP=abcdefgh1234\nOTHERAPP=ijklmnop5678\n");
        for candidate in [
            "# MYAPP=abcdefgh1234\n# OTHERAPP=ijklmnop5678\n",
            "MYAPP=abcdefgh1234 # note\nOTHERAPP=ijklmnop5678 # note\n",
        ] {
            let forms = significant_lines(candidate.as_bytes());
            assert!(lines_overlap(&source, &forms), "{candidate:?} -> {forms:?}");
        }
        // A value containing `#` registers in full only: the exact
        // copy and its trailing-comment form flag, the bare prefix
        // before the `#` does not.
        let source = significant_lines(
            b"TOKEN=abcdefgh#ijklmnop\nOTHER=another-secret-value\nTHIRD=third-secret-value\n",
        );
        let candidate = significant_lines(b"TOKEN=abcdefgh#ijklmnop # note\n");
        assert!(lines_overlap(&source, &candidate));
        let candidate = significant_lines(b"TOKEN=abcdefgh\n");
        assert!(!lines_overlap(&source, &candidate));
        // A quoted value containing ` # ` is not cut at the inner
        // marker; only a comment after the closing quote strips.
        let source = significant_lines(
            b"TOKEN=\"abcdefgh # ijklmnop\"\nOTHER=another-secret-value\nTHIRD=third-secret-value\n",
        );
        let candidate = significant_lines(b"TOKEN=abcdefgh\n");
        assert!(!lines_overlap(&source, &candidate));
        let candidate = significant_lines(b"TOKEN=\"abcdefgh # ijklmnop\" # note\n");
        assert!(lines_overlap(&source, &candidate));
        // Ordinary prose comments and shebangs register nothing, so
        // sharing them cannot hide an ordinary file.
        assert!(significant_lines(
            b"# TODO: rotate the credentials soon\n# note = do not share this\n# congratulations\n#!/bin/sh\n"
        )
        .is_empty());
        // Commented PEM armor / base64 and a bare token carrying a
        // trailing comment still flag on their own.
        let base64 = "A".repeat(64);
        let source = significant_lines(
            format!("-----BEGIN PRIVATE KEY-----\n{base64}\n-----END PRIVATE KEY-----\n")
                .as_bytes(),
        );
        for candidate in [
            "# -----BEGIN PRIVATE KEY-----\n".to_owned(),
            format!("# {base64}\n"),
            format!("{base64} # note\n"),
        ] {
            let forms = significant_lines(candidate.as_bytes());
            assert!(lines_overlap(&source, &forms), "{candidate:?} -> {forms:?}");
        }
        // A long whitespace run before a trailing marker still
        // strips, and one before a non-marker does not (the scan
        // skips the whole run instead of re-scanning it per blank,
        // PR #509 review).
        let blanks = " ".repeat(100_000);
        assert_eq!(
            strip_trailing_comment(&format!("TOKEN=super-secret-value{blanks}# note")),
            Some("TOKEN=super-secret-value")
        );
        assert_eq!(
            strip_trailing_comment(&format!("TOKEN=super-secret-value{blanks}tail")),
            None
        );
        assert_eq!(
            strip_trailing_comment(&format!("TOKEN=super-secret-value{blanks}")),
            None
        );
        // The streaming scanner yields the same forms as the
        // in-memory one for comment shapes.
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("candidate.txt");
        fs::write(
            &path,
            "# TOKEN=super-secret-value\nOTHER=another-secret-value # note\n",
        )?;
        let mut streamed = BTreeSet::new();
        stream_significant_lines(&path, |line| {
            streamed.insert(line.forms.clone());
            true
        })?;
        assert!(
            streamed
                .iter()
                .flatten()
                .any(|form| form == "TOKEN=super-secret-value"),
            "{streamed:?}"
        );
        assert!(
            streamed
                .iter()
                .flatten()
                .any(|form| form == "OTHER=another-secret-value"),
            "{streamed:?}"
        );
        assert_eq!(
            streamed,
            significant_lines(b"# TOKEN=super-secret-value\nOTHER=another-secret-value # note\n")
        );
        Ok(())
    }

    #[test]
    fn trailing_comment_forms_count_as_one_line() -> Result<()> {
        // PR #509 review: a trailing-comment line registers two
        // forms, but overlap must count distinct source lines.
        // Sharing exactly two such lines out of ten is two shared
        // lines, not four forms tripping the four-line rule.
        let mut source_text = String::new();
        for index in 0..10 {
            source_text.push_str(&format!("APP{index}=value-{index}-abcdefgh"));
            if index < 2 {
                source_text.push_str(" # note");
            }
            source_text.push('\n');
        }
        let source = significant_lines(source_text.as_bytes());
        assert_eq!(source.len(), 10);
        let candidate =
            significant_lines(b"APP0=value-0-abcdefgh # note\nAPP1=value-1-abcdefgh # note\n");
        assert!(!lines_overlap(&source, &candidate));
        // The mirror image counts the same: plain source lines
        // shared through a candidate's trailing comments.
        let plain_source = significant_lines(source_text.replace(" # note", "").as_bytes());
        assert!(!lines_overlap(&plain_source, &candidate));
        // Four shared trailing-comment lines still flag outright.
        let candidate = significant_lines(
            b"APP0=value-0-abcdefgh # note\nAPP1=value-1-abcdefgh # note\nAPP2=value-2-abcdefgh # note\nAPP3=value-3-abcdefgh # note\n",
        );
        assert!(lines_overlap(&source, &candidate));
        // A lone non-credential trailing-comment source line copied
        // plain is the whole source, however many forms it has.
        let source = significant_lines(b"MYAPP=abcdefgh1234 # note\n");
        assert_eq!(source.len(), 1);
        let candidate = significant_lines(b"MYAPP=abcdefgh1234\n");
        assert!(lines_overlap(&source, &candidate));
        // And the reverse direction flags identically.
        let source = significant_lines(b"MYAPP=abcdefgh1234\n");
        let candidate = significant_lines(b"MYAPP=abcdefgh1234 # note\n");
        assert!(lines_overlap(&source, &candidate));
        // The streaming candidate check counts lines the same way.
        let dir = tempfile::tempdir()?;
        let print = SourcePrint {
            size: 0,
            path: ".env".to_owned(),
            lines: significant_lines(source_text.as_bytes()),
            oid: None,
            sha256: None,
        };
        fs::write(
            dir.path().join("notes.txt"),
            "APP0=value-0-abcdefgh # note\nAPP1=value-1-abcdefgh # note\n",
        )?;
        assert!(!candidate_file_is_copy(
            dir.path(),
            std::slice::from_ref(&print),
            "notes.txt"
        )?);
        let print = SourcePrint {
            lines: significant_lines(b"MYAPP=abcdefgh1234 # note\n"),
            ..print
        };
        fs::write(dir.path().join("notes.txt"), "MYAPP=abcdefgh1234\n")?;
        assert!(candidate_file_is_copy(
            dir.path(),
            std::slice::from_ref(&print),
            "notes.txt"
        )?);
        Ok(())
    }

    #[test]
    fn plain_and_trailing_spellings_count_as_one_content() -> Result<()> {
        // PR #509 review: a source carrying both spellings of one
        // assignment is one content, so a candidate with a single
        // plain line shares one of four contents, not two of five
        // physical lines tripping the 40% rule.
        let source_text = "MYAPP=abcdefgh1234\nMYAPP=abcdefgh1234 # note\n\
                           OTHER1=ijklmnop5678\nOTHER2=qrstuvwx9012\nOTHER3=yzabcd345678\n";
        let source = significant_lines(source_text.as_bytes());
        assert_eq!(source.len(), 4);
        let candidate = significant_lines(b"MYAPP=abcdefgh1234\n");
        assert!(!lines_overlap(&source, &candidate));
        // The trailing spelling alone, and both spellings together,
        // are the same single content.
        let candidate = significant_lines(b"MYAPP=abcdefgh1234 # note\n");
        assert!(!lines_overlap(&source, &candidate));
        let candidate = significant_lines(b"MYAPP=abcdefgh1234\nMYAPP=abcdefgh1234 # note\n");
        assert!(!lines_overlap(&source, &candidate));
        // That content plus one more is half the source and flags.
        let candidate = significant_lines(b"MYAPP=abcdefgh1234\nOTHER1=ijklmnop5678\n");
        assert!(lines_overlap(&source, &candidate));
        // A source holding only the two spellings is wholly copied
        // by the plain line alone.
        let source = significant_lines(b"MYAPP=abcdefgh1234\nMYAPP=abcdefgh1234 # note\n");
        assert_eq!(source.len(), 1);
        let candidate = significant_lines(b"MYAPP=abcdefgh1234\n");
        assert!(lines_overlap(&source, &candidate));
        // The streaming candidate check counts contents the same way.
        let dir = tempfile::tempdir()?;
        let print = SourcePrint {
            size: 0,
            path: ".env".to_owned(),
            lines: significant_lines(source_text.as_bytes()),
            oid: None,
            sha256: None,
        };
        for (candidate, expected) in [
            ("MYAPP=abcdefgh1234\n", false),
            ("MYAPP=abcdefgh1234 # note\n", false),
            ("MYAPP=abcdefgh1234\nMYAPP=abcdefgh1234 # note\n", false),
            ("MYAPP=abcdefgh1234\nOTHER1=ijklmnop5678\n", true),
        ] {
            fs::write(dir.path().join("notes.txt"), candidate)?;
            assert_eq!(
                candidate_file_is_copy(dir.path(), std::slice::from_ref(&print), "notes.txt")?,
                expected,
                "{candidate:?}"
            );
        }
        // Non-ASCII prose comments register nothing either.
        assert!(
            significant_lines("# 这是一句没有空格的中文注释说明文字啊\n".as_bytes()).is_empty()
        );
        Ok(())
    }

    #[test]
    fn credential_markers_cover_pat_authorization_npmrc_and_pem() {
        // Each source carries extra lines so a single shared line only
        // flags via the credential marker, not the overlap ratios
        // (PR #421 review).
        let filler = "OTHER=another-secret-value\nTHIRD=third-secret-value\nFOURTH=fourth-value\n";
        for line in [
            // PAT segment; the value carries no known token prefix.
            "GITHUB_PAT=abcd1234efgh5678",
            // Header form normalizes to AUTHORIZATION=Bearer …
            "Authorization: Bearer abcdefgh12345678",
            // .npmrc registry line: bare token, AUTHTOKEN segment.
            "//registry.npmjs.org/:_authToken=abcdefgh12345678",
        ] {
            let source = significant_lines(format!("{line}\n{filler}").as_bytes());
            let candidate = significant_lines(format!("{line}\n").as_bytes());
            assert!(lines_overlap(&source, &candidate), "{line}");
        }
        // PEM block: header and single base64 lines flag on their own
        // even though the block has many lines.
        let mut pem = String::from("-----BEGIN PRIVATE KEY-----\n");
        for marker in b"ABCDEFGH" {
            pem.push_str(&(*marker as char).to_string().repeat(64));
            pem.push('\n');
        }
        pem.push_str("-----END PRIVATE KEY-----\n");
        let source = significant_lines(pem.as_bytes());
        for line in [
            "-----BEGIN PRIVATE KEY-----".to_owned(),
            "C".repeat(64),
            "-----END PRIVATE KEY-----".to_owned(),
        ] {
            let candidate = significant_lines(format!("{line}\n").as_bytes());
            assert!(lines_overlap(&source, &candidate), "{line}");
        }
    }

    #[test]
    fn significant_lines_lossy_non_utf8_and_long_line_token() -> Result<()> {
        // GBK/Latin-1 bytes around an ASCII secret line: lossy decode
        // keeps the secret comparable (PR #421 review).
        let mut blob = b"TOKEN=super-secret-value\n# comment ".to_vec();
        blob.extend_from_slice(&[0x81, 0x40, 0xff, 0xfe]);
        blob.push(b'\n');
        let lines = significant_lines(&blob);
        assert!(
            lines
                .iter()
                .flatten()
                .any(|form| form == "TOKEN=super-secret-value"),
            "{lines:?}"
        );
        // An over-long single line becomes a hash token, identical
        // from the in-memory and streaming scanners, and counts as a
        // credential line so one shared copy flags.
        let long_line = format!("TOKEN={}", "a".repeat(COPY_LINE_LIMIT));
        let source = significant_lines(
            format!("{long_line}\nOTHER=another-secret-value\nTHIRD=third-secret-value\n")
                .as_bytes(),
        );
        let candidate = significant_lines(format!("{long_line}\npadding\n").as_bytes());
        assert!(lines_overlap(&source, &candidate));
        let token = candidate
            .iter()
            .flatten()
            .find(|line| line.starts_with("\u{1}long-line-sha256:"))
            .expect("long line token")
            .clone();
        assert!(credential_line(&token));
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("candidate.txt");
        // Trailing whitespace and a missing final newline must not
        // change the token.
        fs::write(&path, format!("  {long_line}   \nnotes"))?;
        let mut streamed = BTreeSet::new();
        stream_significant_lines(&path, |line| {
            streamed.insert(line.forms.clone());
            true
        })?;
        assert!(
            streamed.iter().flatten().any(|form| form == &token),
            "{streamed:?}"
        );
        Ok(())
    }

    #[test]
    fn source_prints_aborts_at_significant_line_limit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut content = String::new();
        for index in 0..=COPY_SOURCE_LINE_LIMIT {
            content.push_str(&format!("KEY{index}=value-{index}-xxxxxx\n"));
        }
        fs::write(dir.path().join(".env"), content)?;
        let run = |args: &[&str]| -> Result<String> {
            Ok(if args.contains(&"--cached") {
                ".env\0".to_owned()
            } else {
                String::new()
            })
        };
        let error = source_prints(dir.path(), &run, protected_path)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("可比对行过多"), "{error}");
        Ok(())
    }

    #[test]
    fn protected_source_pathspecs_cover_predicate_samples() -> Result<()> {
        // Every sample the exact predicate calls protected/hidden must
        // be enumerated by the pathspec pre-filter, backup suffixes and
        // directory variants included (PR #421 review).
        let dir = tempfile::tempdir()?;
        // Direct git invocation: the workspace git() runner needs the
        // native helper, which Linux CI does not provide.
        let run_git = |args: &[&str]| -> Result<String> {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .output()?;
            ensure!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            Ok(String::from_utf8(output.stdout)?)
        };
        run_git(&["init", "-b", "main"])?;
        #[allow(unused_mut)] // the ADS sample is only pushed off Windows
        let mut samples = vec![
            ".env",
            ".env.bak",
            "secret.key",
            "secret.key~",
            "secret.pem~",
            "secret.key.bak",
            "credentials.bak",
            "id_rsa~",
            "auth.json~",
            ".ssh.bak/config",
            ".aws.bak/config",
            ".kube.bak/config",
            ".vela.bak",
            ".vela/hooks/run.sh",
            ".npmrc.bak",
            // Issue #291 variants and standard credential names.
            ".credentials.json.swp",
            "..vela.yaml.swp",
            "#auth.json#",
            "#.vela.yaml#",
            "auth.json.bak1",
            "auth.json (1)",
            "credentials (1).json",
            "auth (1).json",
            "copy of credentials.json",
            "copy of .vela.yaml",
            "auth.json-2024",
            "auth.json.rej",
            "server.pem.rej",
            "server.pem-2024",
            "auth - copy.json",
            // Issue #445: Chinese Windows copy names enumerate too.
            "auth - 副本.json",
            "auth - 副本 (2).json",
            "secrets - 副本.yaml",
            "application_default_credentials.json",
            "service-account.json",
            "service_account_key.json",
            "prod.env",
            "kubeconfig",
            ".kubeconfig",
            "cert.ppk",
            "keystore.jks",
            "krb5.keytab",
            "vault.kdbx",
            "terraform.tfstate",
            "prod.tfvars",
            "secrets.yaml",
            ".secrets/config",
            // PR #432 review: leading-dot forms, swap numbering and
            // GNOME/old-Windows copy forms must enumerate too.
            "..npmrc",
            "..vela.yaml",
            "..ssh/config",
            ".service-account.json",
            ".application_default_credentials.json",
            "..vela.yaml.swn",
            "auth (copy).json",
            "auth.json (copy)",
            "auth (another copy).json",
            "copy of auth (1).json",
            "Copy (2) of auth.json",
            "#auth.json.bak#",
            "#.env.local#",
            // PR #432 review, fifth round: >= 3 leading dots and
            // dot + copy prefix must enumerate too.
            "...npmrc",
            "...auth.json",
            "...id_rsa",
            "...vela.yaml",
            "...ssh/config",
            ".copy of auth.json",
            "..copy of auth.json",
            ".copy (2) of auth.json",
            // Issue #441: directory-segment forms. The exact predicate
            // matches any segment, so a source under a directory named
            // like a credential file must enumerate too; git glob `*`
            // does not cross `/`, so these need the derived `/**`
            // forms. The `segment/` prefix keeps them from colliding
            // with the file-form samples above.
            "segment/prod.env/nested/x.txt",
            "segment/service-account.json/x.txt",
            "segment/service_account_key.json/x.txt",
            "segment/application_default_credentials.json/x.txt",
            "segment/secrets.yaml/x.txt",
            "segment/secrets.yml/x.txt",
            "segment/cert.ppk/x.txt",
            "segment/keystore.jks/x.txt",
            "segment/krb5.keytab/x.txt",
            "segment/vault.kdbx/x.txt",
            "segment/terraform.tfstate/x.txt",
            "segment/prod.tfvars/x.txt",
            "segment/auth.json/x.txt",
            "segment/foo.key/x.txt",
            "segment/server.pem/x.txt",
            "segment/cert.pfx/x.txt",
            "segment/cert.p12/x.txt",
            "segment/app.keystore/x.txt",
            "segment/id_rsa/x.txt",
            "segment/.npmrc/x.txt",
            "segment/.netrc/x.txt",
            "segment/.git-credentials/x.txt",
            "segment/.pypirc/x.txt",
            "segment/.pgpass/x.txt",
            "segment/.credentials.json.swp/x.txt",
            "segment/.auth.json/x.txt",
            "segment/.id_rsa/x.txt",
            "segment/.service-account.json/x.txt",
            "segment/.application_default_credentials.json/x.txt",
            "segment/server.pem-2024/x.txt",
            "segment/secret.key.bak/x.txt",
            "segment/auth.json (1)/x.txt",
            "segment/kubeconfig/x.txt",
        ];
        #[cfg(not(windows))]
        samples.push("foo.key:stream");
        for sample in &samples {
            let path = dir.path().join(sample);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&path, "x")?;
            assert!(hidden_path(sample), "{sample} should be hidden");
        }
        let pathspecs = protected_source_pathspecs();
        let mut args: Vec<&str> = vec!["ls-files", "--others", "--exclude-standard", "-z", "--"];
        args.extend(pathspecs.iter().map(String::as_str));
        let listing = run_git(&args)?;
        let listed: BTreeSet<&str> = listing.split_terminator('\0').collect();
        for sample in &samples {
            assert!(
                listed.contains(sample),
                "{sample} not enumerated: {listed:?}"
            );
        }
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn diff_hides_untracked_protected_copy_and_recreated_rename() -> Result<()> {
        let (dir, base) = repo()?;
        // Ignored, untracked `.env`: not in the base tree, so git
        // rename/copy detection has no source to match against.
        fs::write(dir.path().join(".gitignore"), ".env\n")?;
        let secret = "TOKEN=super-secret-value\nOTHER=another-secret-value\n";
        fs::write(dir.path().join(".env"), secret)?;
        fs::write(dir.path().join("notes.txt"), secret)?;
        fs::write(dir.path().join("main.txt"), "changed\n")?;
        let text = diff(dir.path(), &base)?;
        assert!(text.contains("+changed"), "{text}");
        assert!(!text.contains("super-secret"), "{text}");
        assert!(text.contains("notes.txt"), "{text}");
        // Partial copy: one credential line pasted into a new file.
        fs::write(
            dir.path().join("partial.txt"),
            "header\nTOKEN=super-secret-value\n",
        )?;
        let text = diff(dir.path(), &base)?;
        assert!(!text.contains("super-secret"), "{text}");
        assert!(text.contains("partial.txt"), "{text}");
        // Renamed away and recreated: the recreated source still
        // fingerprints the renamed copy.
        fs::rename(dir.path().join(".env"), dir.path().join("moved.txt"))?;
        fs::write(dir.path().join(".env"), secret)?;
        let text = diff(dir.path(), &base)?;
        assert!(!text.contains("super-secret"), "{text}");
        assert!(text.contains("moved.txt"), "{text}");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn review_diff_refuses_untracked_protected_copy() -> Result<()> {
        let (dir, base) = repo()?;
        fs::write(dir.path().join(".gitignore"), ".env\n")?;
        let secret = "TOKEN=super-secret-value\n";
        fs::write(dir.path().join(".env"), secret)?;
        fs::write(dir.path().join("notes.txt"), secret)?;
        let error = review_diff(dir.path(), &base).err().unwrap().to_string();
        assert!(error.contains("notes.txt"), "{error}");
        assert!(!error.contains("super-secret"), "{error}");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn diff_hides_padded_copy_and_copy_of_large_source() -> Result<()> {
        let (dir, base) = repo()?;
        fs::write(dir.path().join(".gitignore"), ".env\n")?;
        let secret = "TOKEN=super-secret-value\nOTHER=another-secret-value\n";
        fs::write(dir.path().join(".env"), secret)?;
        // Copy padded past the old 4 MiB candidate limit: streaming
        // overlap still catches it (PR #421 review).
        let mut padded = secret.to_owned();
        padded.push_str(&"padding line\n".repeat(400_000));
        fs::write(dir.path().join("big.log"), padded)?;
        fs::write(dir.path().join("main.txt"), "changed\n")?;
        let text = diff(dir.path(), &base)?;
        assert!(!text.contains("super-secret"), "padded copy leaked");
        assert!(text.contains("big.log"), "{text}");
        // Source past the old 1 MiB line limit, copy of just its
        // secret lines: still caught.
        let mut large_source = secret.to_owned();
        large_source.push_str(&"FILLER=some filler value\n".repeat(60_000));
        fs::write(dir.path().join(".env"), large_source)?;
        fs::remove_file(dir.path().join("big.log"))?;
        fs::write(dir.path().join("notes.txt"), secret)?;
        let text = diff(dir.path(), &base)?;
        assert!(!text.contains("super-secret"), "large-source copy leaked");
        assert!(text.contains("notes.txt"), "{text}");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn diff_and_review_hide_base_side_copy_removed_lines() -> Result<()> {
        let (dir, _base) = repo()?;
        fs::write(dir.path().join(".gitignore"), ".env\n")?;
        let secret = "TOKEN=super-secret-value\n";
        fs::write(dir.path().join(".env"), secret)?;
        // The copy is committed into the base; deleting it (or
        // removing its secret line) must not print the secret as a
        // removed line (PR #421 review).
        fs::write(dir.path().join("notes.txt"), secret)?;
        git(dir.path(), &["add", "-A"])?;
        git(dir.path(), &["commit", "-m", "notes"])?;
        let base = git(dir.path(), &["rev-parse", "HEAD"])?;
        fs::remove_file(dir.path().join("notes.txt"))?;
        fs::write(dir.path().join("main.txt"), "changed\n")?;
        let text = diff(dir.path(), &base)?;
        assert!(
            !text.contains("super-secret"),
            "deleted copy leaked: {text}"
        );
        assert!(text.contains("notes.txt"), "{text}");
        let error = review_diff(dir.path(), &base).err().unwrap().to_string();
        assert!(error.contains("notes.txt"), "{error}");
        // Modified instead of deleted: secret line removed in the
        // worktree still leaks via the base side without the check.
        fs::write(dir.path().join("notes.txt"), "harmless\n")?;
        let text = diff(dir.path(), &base)?;
        assert!(
            !text.contains("super-secret"),
            "modified copy leaked: {text}"
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn diff_and_review_hide_non_utf8_base_copy() -> Result<()> {
        let (dir, _base) = repo()?;
        fs::write(dir.path().join(".gitignore"), ".env\n")?;
        fs::write(dir.path().join(".env"), "TOKEN=super-secret-value\n")?;
        // Committed copy in a non-UTF-8 encoding: git still diffs it
        // as text, so deleting it must not print the secret line
        // (PR #421 review).
        let mut copy = b"TOKEN=super-secret-value\n# comment ".to_vec();
        copy.extend_from_slice(&[0x81, 0x40, 0xff, 0xfe]);
        copy.push(b'\n');
        fs::write(dir.path().join("notes.txt"), copy)?;
        git(dir.path(), &["add", "-A"])?;
        git(dir.path(), &["commit", "-m", "notes"])?;
        let base = git(dir.path(), &["rev-parse", "HEAD"])?;
        fs::remove_file(dir.path().join("notes.txt"))?;
        fs::write(dir.path().join("main.txt"), "changed\n")?;
        let text = diff(dir.path(), &base)?;
        assert!(
            !text.contains("super-secret"),
            "non-UTF-8 copy leaked: {text}"
        );
        assert!(text.contains("notes.txt"), "{text}");
        let error = review_diff(dir.path(), &base).err().unwrap().to_string();
        assert!(error.contains("notes.txt"), "{error}");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn diff_and_review_hide_copy_deleted_with_its_source() -> Result<()> {
        let (dir, _base) = repo()?;
        // Source and copy both committed, both deleted: the worktree
        // has no source left, so the base's own protected source must
        // fingerprint the copy (PR #421 review).
        let secret = "TOKEN=super-secret-value\n";
        fs::write(dir.path().join(".env"), secret)?;
        fs::write(dir.path().join("notes.txt"), secret)?;
        git(dir.path(), &["add", "-f", ".env"])?;
        git(dir.path(), &["add", "notes.txt"])?;
        git(dir.path(), &["commit", "-m", "env and copy"])?;
        let base = git(dir.path(), &["rev-parse", "HEAD"])?;
        fs::remove_file(dir.path().join(".env"))?;
        fs::remove_file(dir.path().join("notes.txt"))?;
        fs::write(dir.path().join("main.txt"), "changed\n")?;
        let text = diff(dir.path(), &base)?;
        assert!(text.contains("+changed"), "{text}");
        assert!(
            !text.contains("super-secret"),
            "copy deleted with source leaked: {text}"
        );
        assert!(text.contains("notes.txt"), "{text}");
        let error = review_diff(dir.path(), &base).err().unwrap().to_string();
        assert!(error.contains("notes.txt"), "{error}");
        assert!(!error.contains("super-secret"), "{error}");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn diff_hides_over_long_single_line_copy() -> Result<()> {
        let (dir, base) = repo()?;
        fs::write(dir.path().join(".gitignore"), ".env\n")?;
        // One credential line past the old 256 KiB comparison limit,
        // copied with padding so exact hashing cannot catch it; the
        // streaming hash token must (PR #421 review).
        let long_line = format!("TOKEN={}", "a".repeat(300_000));
        let mut source = long_line.clone();
        source.push('\n');
        for index in 0..8 {
            source.push_str(&format!("OTHER{index}=another-secret-value\n"));
        }
        fs::write(dir.path().join(".env"), source)?;
        fs::write(
            dir.path().join("notes.txt"),
            format!("{long_line}\npadding\n"),
        )?;
        fs::write(dir.path().join("main.txt"), "changed\n")?;
        let text = diff(dir.path(), &base)?;
        assert!(text.contains("+changed"), "{text}");
        assert!(!text.contains(&"a".repeat(100)), "long-line copy leaked");
        assert!(text.contains("notes.txt"), "{text}");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn diff_fails_closed_when_protected_sources_exceed_limit() -> Result<()> {
        let (dir, base) = repo()?;
        for index in 0..=COPY_SOURCE_LIMIT {
            fs::write(dir.path().join(format!("secret{index}.key")), "x")?;
        }
        fs::write(dir.path().join("main.txt"), "changed\n")?;
        let error = diff(dir.path(), &base).err().unwrap().to_string();
        assert!(error.contains("受保护文件过多"), "{error}");
        assert!(error.contains("未指纹"), "{error}");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn checkpoint_excludes_untracked_protected_copy_and_restore_preserves_it() -> Result<()> {
        let (dir, _base) = repo()?;
        fs::write(dir.path().join(".gitignore"), ".env\n")?;
        let secret = "TOKEN=super-secret-value\n";
        fs::write(dir.path().join(".env"), secret)?;
        fs::write(dir.path().join("notes.txt"), secret)?;
        fs::write(dir.path().join("ordinary.txt"), "ordinary\n")?;
        fs::write(dir.path().join("main.txt"), "checkpoint\n")?;
        let reference = "refs/vela/checkpoints/test/1";
        checkpoint(dir.path(), reference, false)?;
        // The copy never enters the checkpoint tree; ordinary files do.
        assert!(git(dir.path(), &["show", &format!("{reference}:notes.txt")]).is_err());
        assert_eq!(
            git(dir.path(), &["show", &format!("{reference}:ordinary.txt")])?,
            "ordinary"
        );
        // Restore reverts ordinary files but preserves the copy, like
        // the protected original it was excluded with.
        fs::write(dir.path().join("main.txt"), "later\n")?;
        checkpoint(dir.path(), reference, true)?;
        assert_eq!(
            fs::read_to_string(dir.path().join("main.txt"))?.replace("\r\n", "\n"),
            "checkpoint\n"
        );
        assert_eq!(fs::read_to_string(dir.path().join("notes.txt"))?, secret);
        assert_eq!(fs::read_to_string(dir.path().join(".env"))?, secret);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn checkpoint_excludes_copy_of_staged_protected_version() -> Result<()> {
        // issue #489: `.env` staged at v2, rolled back to v1 in the
        // worktree, and copied to notes.txt. The worktree copy check
        // only fingerprinted v1, so v2 entered the snapshot tree and
        // the staged check exempted the same content for matching
        // the snapshot.
        let (dir, _base) = repo()?;
        let staged_secret = "API_TOKEN=fake-489-staged-value\nOTHER=fake-489-other\n";
        fs::write(dir.path().join(".env"), staged_secret)?;
        fs::write(dir.path().join("notes.txt"), staged_secret)?;
        fs::write(dir.path().join("staged.txt"), "staged ordinary\n")?;
        git(
            dir.path(),
            &["add", "-f", ".env", "notes.txt", "staged.txt"],
        )?;
        let staged_oid = git(dir.path(), &["rev-parse", ":.env"])?;
        // Worktree `.env` rolls back; the copy and a partial copy
        // carrying only the credential line stay at v2.
        fs::write(
            dir.path().join(".env"),
            "API_TOKEN=fake-489-worktree-value\n",
        )?;
        fs::write(
            dir.path().join("partial.txt"),
            "API_TOKEN=fake-489-staged-value\npadding\n",
        )?;
        fs::write(dir.path().join("ordinary.txt"), "ordinary\n")?;
        fs::write(dir.path().join("main.txt"), "checkpoint\n")?;
        let reference = "refs/vela/checkpoints/test/1";
        checkpoint(dir.path(), reference, false)?;
        // Neither copy enters the snapshot or the staged parent
        // tree, and the staged secret blob is not reachable from
        // the checkpoint at all; ordinary files still snapshot.
        assert!(git(dir.path(), &["show", &format!("{reference}:notes.txt")]).is_err());
        assert!(git(dir.path(), &["show", &format!("{reference}:partial.txt")]).is_err());
        assert!(git(dir.path(), &["show", &format!("{reference}^2:notes.txt")]).is_err());
        assert!(git(dir.path(), &["show", &format!("{reference}^2:.env")]).is_err());
        assert_eq!(
            git(dir.path(), &["show", &format!("{reference}^2:staged.txt")])?,
            "staged ordinary"
        );
        assert_eq!(
            git(dir.path(), &["show", &format!("{reference}:ordinary.txt")])?,
            "ordinary"
        );
        let reachable = git(
            dir.path(),
            &["rev-list", "--objects", reference, "--not", "HEAD"],
        )?;
        assert!(
            !reachable
                .lines()
                .any(|line| line.starts_with(staged_oid.as_str())),
            "staged secret blob reachable from checkpoint: {reachable}"
        );
        // Restore preserves the copies and the rolled-back `.env`,
        // and does not stage the copy back into the real index.
        fs::write(dir.path().join("main.txt"), "later\n")?;
        checkpoint(dir.path(), reference, true)?;
        assert_eq!(
            fs::read_to_string(dir.path().join("main.txt"))?.replace("\r\n", "\n"),
            "checkpoint\n"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("notes.txt"))?,
            staged_secret
        );
        assert_eq!(
            fs::read_to_string(dir.path().join(".env"))?,
            "API_TOKEN=fake-489-worktree-value\n"
        );
        assert!(git(dir.path(), &["show", ":notes.txt"]).is_err());
        assert!(git(dir.path(), &["show", ":.env"]).is_err());
        assert_eq!(
            git(dir.path(), &["show", ":staged.txt"])?,
            "staged ordinary"
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn checkpoint_excludes_copy_of_unmerged_protected_stage() -> Result<()> {
        // issue #489, unmerged variant: no staged snapshot is
        // recorded, but each conflict stage is still a staged
        // protected version a worktree copy could carry in.
        let (dir, _base) = repo()?;
        fs::write(dir.path().join(".env"), "API_TOKEN=fake-489-base\n")?;
        git(dir.path(), &["add", "-f", ".env"])?;
        git(dir.path(), &["commit", "-m", "env base"])?;
        git(dir.path(), &["checkout", "-b", "side"])?;
        let side_secret = "API_TOKEN=fake-489-side-value\n";
        fs::write(dir.path().join(".env"), side_secret)?;
        git(dir.path(), &["add", "-f", ".env"])?;
        git(dir.path(), &["commit", "-m", "env side"])?;
        git(dir.path(), &["checkout", "main"])?;
        fs::write(dir.path().join(".env"), "API_TOKEN=fake-489-main-value\n")?;
        git(dir.path(), &["add", "-f", ".env"])?;
        git(dir.path(), &["commit", "-m", "env main"])?;
        // The merge conflicts on `.env`; the worktree copy carries
        // the side stage's content.
        let _ = git(dir.path(), &["merge", "side"]);
        fs::write(dir.path().join("notes.txt"), side_secret)?;
        fs::write(dir.path().join("ordinary.txt"), "ordinary\n")?;
        fs::write(dir.path().join("main.txt"), "checkpoint\n")?;
        let reference = "refs/vela/checkpoints/test/1";
        checkpoint(dir.path(), reference, false)?;
        assert!(git(dir.path(), &["show", &format!("{reference}:notes.txt")]).is_err());
        assert_eq!(
            git(dir.path(), &["show", &format!("{reference}:ordinary.txt")])?,
            "ordinary"
        );
        assert_eq!(
            git(dir.path(), &["show", &format!("{reference}:.env")])?,
            "API_TOKEN=fake-489-main-value"
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn checkpoint_pins_tracked_protected_to_head_and_restore_preserves_current() -> Result<()> {
        let (dir, _base) = repo()?;
        fs::write(dir.path().join(".env"), "TOKEN=head-secret\n")?;
        git(dir.path(), &["add", "-f", ".env"])?;
        git(dir.path(), &["commit", "-m", "env"])?;
        fs::write(dir.path().join(".env"), "TOKEN=worktree-secret\n")?;
        fs::write(dir.path().join("credentials.json"), "untracked-secret")?;
        fs::write(dir.path().join("main.txt"), "checkpoint\n")?;
        let reference = "refs/vela/checkpoints/test/1";
        checkpoint(dir.path(), reference, false)?;
        // Tracked protected file is pinned to HEAD; untracked is absent.
        assert_eq!(
            git(dir.path(), &["show", &format!("{reference}:.env")])?,
            "TOKEN=head-secret"
        );
        assert!(git(
            dir.path(),
            &["show", &format!("{reference}:credentials.json")]
        )
        .is_err());
        // Restore reverts ordinary files, keeps current protected files.
        fs::write(dir.path().join("main.txt"), "later\n")?;
        fs::write(dir.path().join(".env"), "TOKEN=current-secret\n")?;
        checkpoint(dir.path(), reference, true)?;
        // read-tree -u may check out with CRLF under autocrlf on Windows.
        assert_eq!(
            fs::read_to_string(dir.path().join("main.txt"))?.replace("\r\n", "\n"),
            "checkpoint\n"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join(".env"))?,
            "TOKEN=current-secret\n"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("credentials.json"))?,
            "untracked-secret"
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn checkpoint_restore_does_not_write_protected_blobs() -> Result<()> {
        // issue #272: restore used to `add -A` the current worktree
        // twice with no exclusions, hashing current protected files
        // (and their copies) into the object store as dangling blobs
        // recoverable via fsck/cat-file until gc prune.
        let (dir, _base) = repo()?;
        fs::write(dir.path().join(".env"), "FAKE_VALUE=old-272-aaaa\n")?;
        fs::write(dir.path().join("notes.txt"), "ordinary\n")?;
        git(dir.path(), &["add", "-f", ".env", "notes.txt"])?;
        git(dir.path(), &["commit", "-m", "env and notes"])?;
        fs::write(dir.path().join("main.txt"), "checkpoint\n")?;
        // Creation enumerates candidates with ls-files --modified on
        // a stat-less temp index; that content check must not hash
        // the modified tracked secret into the object store either.
        fs::write(dir.path().join(".env"), "FAKE_VALUE=creation-272-bbbb\n")?;
        let creation_oid = git(dir.path(), &["hash-object", ".env"])?;
        assert_ne!(creation_oid, git(dir.path(), &["rev-parse", "HEAD:.env"])?);
        let reference = "refs/vela/checkpoints/test/1";
        checkpoint(dir.path(), reference, false)?;
        // The checkpoint pins the tracked protected file to HEAD's blob,
        // never the current content, and the blob the enumeration hashed
        // never reaches the real object store (issue #272, PR #423:
        // `cat-file -e` only proves it when the two oids differ, which the
        // assert above now guarantees).
        assert_eq!(
            git(dir.path(), &["rev-parse", &format!("{reference}:.env")])?,
            git(dir.path(), &["rev-parse", "HEAD:.env"])?
        );
        assert!(git(dir.path(), &["cat-file", "-e", &creation_oid]).is_err());
        // Current secrets: tracked protected modified, tracked file
        // turned into its copy (same credential line, different oid
        // so the blob source is distinguishable), untracked
        // protected plus its copy.
        fs::write(dir.path().join("main.txt"), "later\n")?;
        fs::write(dir.path().join(".env"), "FAKE_VALUE=current-272-cccc\n")?;
        fs::write(
            dir.path().join("notes.txt"),
            "FAKE_VALUE=current-272-cccc\nextra line\n",
        )?;
        fs::write(dir.path().join("credentials.json"), "untracked-secret-272")?;
        fs::write(dir.path().join("copy.txt"), "untracked-secret-272")?;
        // hash-object without -w computes the oid without writing it.
        let env_oid = git(dir.path(), &["hash-object", ".env"])?;
        let notes_oid = git(dir.path(), &["hash-object", "notes.txt"])?;
        let credentials_oid = git(dir.path(), &["hash-object", "credentials.json"])?;
        checkpoint(dir.path(), reference, true)?;
        assert_eq!(
            fs::read_to_string(dir.path().join("main.txt"))?.replace("\r\n", "\n"),
            "checkpoint\n"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join(".env"))?,
            "FAKE_VALUE=current-272-cccc\n"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("notes.txt"))?,
            "FAKE_VALUE=current-272-cccc\nextra line\n"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("credentials.json"))?,
            "untracked-secret-272"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("copy.txt"))?,
            "untracked-secret-272"
        );
        // Neither secret (nor the copies carrying them) entered the
        // object store during restore.
        assert!(git(dir.path(), &["cat-file", "-e", &env_oid]).is_err());
        assert!(git(dir.path(), &["cat-file", "-e", &notes_oid]).is_err());
        assert!(git(dir.path(), &["cat-file", "-e", &credentials_oid]).is_err());
        // A deleted tracked protected file stays deleted: the
        // checkpoint's pinned copy is not resurrected.
        fs::remove_file(dir.path().join(".env"))?;
        fs::write(dir.path().join("main.txt"), "later again\n")?;
        checkpoint(dir.path(), reference, true)?;
        assert_eq!(
            fs::read_to_string(dir.path().join("main.txt"))?.replace("\r\n", "\n"),
            "checkpoint\n"
        );
        assert!(!dir.path().join(".env").exists());
        // A protected file replaced by a non-empty directory: the
        // directory stays, ordinary files still revert, and restore
        // does not fail trying to delete the path.
        fs::create_dir(dir.path().join(".env"))?;
        fs::write(dir.path().join(".env").join("inner.txt"), "inner\n")?;
        fs::write(dir.path().join("main.txt"), "later yet again\n")?;
        checkpoint(dir.path(), reference, true)?;
        assert_eq!(
            fs::read_to_string(dir.path().join("main.txt"))?.replace("\r\n", "\n"),
            "checkpoint\n"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join(".env").join("inner.txt"))?,
            "inner\n"
        );
        // The temporary index/object directory that held the hashed
        // secret is gone, not silently left under .git.
        let leftovers: Vec<_> = fs::read_dir(dir.path().join(".git"))?
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("vela-index-")
            })
            .collect();
        assert!(leftovers.is_empty(), "vela-index-* residue left behind");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn checkpoint_ancestor_directory_does_not_write_protected_blobs() -> Result<()> {
        // PR #423 review: a tracked file replaced by a directory
        // holding a protected file (or its copy) made the explicit
        // ancestor add recurse into it and hash the secret into the
        // real object store; a preserved copy replaced by a
        // directory made restore fail on the ancestor entry.
        let (dir, _base) = repo()?;
        fs::write(dir.path().join("foo"), "ordinary\n")?;
        fs::write(dir.path().join("notes.txt"), "ordinary\n")?;
        git(dir.path(), &["add", "-A"])?;
        git(dir.path(), &["commit", "-m", "foo and notes"])?;
        // Creation: foo is now a directory with a secret and an
        // ordinary file inside.
        fs::remove_file(dir.path().join("foo"))?;
        fs::create_dir(dir.path().join("foo"))?;
        fs::write(
            dir.path().join("foo").join(".env"),
            "FAKE_VALUE=ancestor-272-dddd\n",
        )?;
        fs::write(dir.path().join("foo").join("bar.txt"), "bar\n")?;
        fs::write(dir.path().join("main.txt"), "checkpoint\n")?;
        let secret_oid = git(dir.path(), &["hash-object", "foo/.env"])?;
        let reference = "refs/vela/checkpoints/test/1";
        checkpoint(dir.path(), reference, false)?;
        assert!(git(dir.path(), &["cat-file", "-e", &secret_oid]).is_err());
        assert!(git(dir.path(), &["show", &format!("{reference}:foo/.env")]).is_err());
        assert_eq!(
            git(dir.path(), &["cat-file", "-t", &format!("{reference}:foo")])?,
            "tree"
        );
        assert_eq!(
            git(dir.path(), &["show", &format!("{reference}:foo/bar.txt")])?,
            "bar"
        );
        // Restore with the tracked notes.txt replaced by a directory
        // holding a copy of the secret: the directory stays,
        // ordinary files revert, restore does not fail.
        fs::remove_file(dir.path().join("notes.txt"))?;
        fs::create_dir(dir.path().join("notes.txt"))?;
        fs::write(
            dir.path().join("notes.txt").join("copy.txt"),
            "FAKE_VALUE=ancestor-272-dddd\n",
        )?;
        fs::write(dir.path().join("main.txt"), "later\n")?;
        checkpoint(dir.path(), reference, true)?;
        assert_eq!(
            fs::read_to_string(dir.path().join("main.txt"))?.replace("\r\n", "\n"),
            "checkpoint\n"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("notes.txt").join("copy.txt"))?,
            "FAKE_VALUE=ancestor-272-dddd\n"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("foo").join(".env"))?,
            "FAKE_VALUE=ancestor-272-dddd\n"
        );
        // The temporary index/object directory (which held the
        // hashed secret) is gone, not silently left under .git.
        let leftovers: Vec<_> = fs::read_dir(dir.path().join(".git"))?
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("vela-index-")
            })
            .collect();
        assert!(leftovers.is_empty(), "vela-index-* residue left behind");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn checkpoint_restore_clears_pre_restore_staging_from_real_index() -> Result<()> {
        // issue #162: restore used to update only the temp index, so
        // content staged before the restore survived in the real index
        // and could still be committed from a terminal afterwards.
        let (dir, _base) = repo()?;
        fs::write(dir.path().join("main.txt"), "checkpoint\n")?;
        let reference = "refs/vela/checkpoints/test/1";
        checkpoint(dir.path(), reference, false)?;
        // Stage a different version plus a new file, then diverge the
        // worktree further (status MM / A).
        fs::write(dir.path().join("main.txt"), "staged\n")?;
        fs::write(dir.path().join("added.txt"), "staged new\n")?;
        git(dir.path(), &["add", "-A"])?;
        fs::write(dir.path().join("main.txt"), "worktree\n")?;
        checkpoint(dir.path(), reference, true)?;
        // Worktree is the checkpoint; the staged new file is gone.
        assert_eq!(
            fs::read_to_string(dir.path().join("main.txt"))?.replace("\r\n", "\n"),
            "checkpoint\n"
        );
        assert!(!dir.path().join("added.txt").exists());
        // Real index is back at HEAD: nothing staged, the restored
        // change shows as purely unstaged.
        assert_eq!(git(dir.path(), &["diff", "--cached", "--name-only"])?, "");
        assert_eq!(git(dir.path(), &["show", ":main.txt"])?, "base");
        assert_eq!(git(dir.path(), &["status", "--porcelain"])?, " M main.txt");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn checkpoint_refuses_to_overwrite_existing_reference() -> Result<()> {
        // issue #137: a retry after a failed DB registration must not
        // silently overwrite the unregistered snapshot at the same ref.
        let (dir, _base) = repo()?;
        let reference = "refs/vela/checkpoints/test/1";
        fs::write(dir.path().join("main.txt"), "first\n")?;
        checkpoint(dir.path(), reference, false)?;
        let first = git(dir.path(), &["rev-parse", reference])?;
        fs::write(dir.path().join("main.txt"), "second\n")?;
        assert!(checkpoint(dir.path(), reference, false).is_err());
        assert_eq!(git(dir.path(), &["rev-parse", reference])?, first);
        assert_eq!(
            git(dir.path(), &["show", &format!("{reference}:main.txt")])?,
            "first"
        );
        Ok(())
    }

    #[test]
    fn child_env_whitelist_drops_credentials_and_git_execution_surface() {
        for allowed in [
            "PATH",
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "SystemRoot",
            "TEMP",
            "LANG",
            "LC_ALL",
            "http_proxy",
            "HTTPS_PROXY",
        ] {
            assert!(
                child_env_allowed(allowed, ChildEnvTier::Restricted),
                "{allowed} should pass"
            );
        }
        for dropped in [
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GITLAB_TOKEN",
            "AWS_SECRET_ACCESS_KEY",
            "GIT_SSH_COMMAND",
            "GIT_ASKPASS",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_GLOBAL",
            "GIT_EXTERNAL_DIFF",
            "VELA_TASK_BUDGET_USD",
            "PYTHONPATH",
            "NODE_OPTIONS",
            "LD_PRELOAD",
        ] {
            for tier in [
                ChildEnvTier::Restricted,
                ChildEnvTier::Build,
                ChildEnvTier::Trusted,
            ] {
                assert!(
                    !child_env_allowed(dropped, tier),
                    "{dropped} must be dropped for {tier:?}"
                );
            }
        }
    }

    #[test]
    fn sanitize_child_env_keeps_only_whitelist_and_explicit_values() {
        let mut command = Command::new("vela-env-probe");
        sanitize_child_env(&mut command);
        for (name, value) in command.get_envs() {
            assert!(value.is_some(), "cleared entries must not linger");
            let name = name.to_str().expect("whitelist names are UTF-8");
            // On Windows the synthesized system-default PSModulePath
            // is set explicitly; it must be exactly that value, never
            // the inherited one (issue #274).
            if cfg!(windows) && name.eq_ignore_ascii_case("PSModulePath") {
                assert_eq!(
                    value,
                    default_ps_module_path(
                        std::env::var_os("ProgramFiles").as_deref(),
                        std::env::var_os("SystemRoot").as_deref(),
                    )
                    .as_deref(),
                    "PSModulePath must be the synthesized system default"
                );
                continue;
            }
            assert!(
                child_env_allowed(name, ChildEnvTier::Restricted),
                "{name} leaked to child env"
            );
        }
        // Explicit caller values layered after the clear still apply.
        command.env("VELA_TASK_ID", "task-1");
        assert!(command
            .get_envs()
            .any(|(name, value)| name == "VELA_TASK_ID" && value.is_some()));
    }

    #[test]
    fn child_env_tiers_gate_credential_session_and_toolchain_vars() {
        // Issue #274: credential/session handles reach only Trusted
        // children (Vela's git/gh/glab, the user's terminal); toolchain
        // homes reach Build (verify scripts) and Trusted, never the
        // Restricted third-party children (ACP/MCP/model).
        for trusted_only in [
            "SSH_AUTH_SOCK",
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "XDG_CONFIG_HOME",
            "GH_CONFIG_DIR",
            "GLAB_CONFIG_DIR",
        ] {
            assert!(
                !child_env_allowed(trusted_only, ChildEnvTier::Restricted),
                "{trusted_only} must not reach restricted children"
            );
            assert!(
                !child_env_allowed(trusted_only, ChildEnvTier::Build),
                "{trusted_only} must not reach build children"
            );
            assert!(
                child_env_allowed(trusted_only, ChildEnvTier::Trusted),
                "{trusted_only} should reach trusted children"
            );
            // Windows env names are case-insensitive; the gate must be too.
            assert!(
                !child_env_allowed(&trusted_only.to_ascii_lowercase(), ChildEnvTier::Restricted),
                "lowercase {trusted_only} must not reach restricted children"
            );
        }
        for build_and_trusted in [
            "PSModulePath",
            "CARGO_HOME",
            "RUSTUP_HOME",
            "JAVA_HOME",
            "DOTNET_ROOT",
            "GOPATH",
        ] {
            assert!(
                !child_env_allowed(build_and_trusted, ChildEnvTier::Restricted),
                "{build_and_trusted} must not reach restricted children"
            );
            assert!(child_env_allowed(build_and_trusted, ChildEnvTier::Build));
            assert!(child_env_allowed(build_and_trusted, ChildEnvTier::Trusted));
        }
    }

    #[test]
    fn default_ps_module_path_uses_only_system_locations() {
        // Issue #274: restricted children get system-default module
        // paths, not the inherited (possibly user/custom) PSModulePath
        // and not the per-user Documents module dir. Roots are absolute
        // (issue #435); Windows forms must be recognized even when the
        // test runs on Linux CI.
        let path = default_ps_module_path(
            Some(std::ffi::OsStr::new("C:\\Program Files")),
            Some(std::ffi::OsStr::new("C:\\Windows")),
        )
        .expect("both OS locations present");
        let parts: Vec<_> = path
            .to_string_lossy()
            .split(';')
            .map(str::to_owned)
            .collect();
        assert_eq!(parts.len(), 2);
        assert!(
            parts[0].ends_with("WindowsPowerShell/Modules")
                || parts[0].ends_with("WindowsPowerShell\\Modules")
        );
        assert!(parts[1].ends_with("v1.0/Modules") || parts[1].ends_with("v1.0\\Modules"));
        assert!(!path.to_string_lossy().contains("Documents"));
        assert_eq!(default_ps_module_path(None, None), None);
    }

    #[test]
    fn default_ps_module_path_rejects_empty_relative_and_drive_relative_roots() {
        // Issue #435: a relative synthesized entry would resolve
        // against the child's (model-writable) working directory, so
        // empty / relative / drive-relative / root-relative roots
        // contribute nothing instead of a relative module path.
        let os = std::ffi::OsStr::new;
        for (program_files, system_root) in [
            ("", ""),
            ("ProgramFiles", "Windows"),
            ("C:Program Files", "C:"),
            ("C:foo", "C:bar"),
            ("\\Program Files", "\\Windows"),
            ("..\\Program Files", ".\\Windows"),
            ("\\\\serveronly", "\\\\server\\"),
        ] {
            assert_eq!(
                default_ps_module_path(Some(os(program_files)), Some(os(system_root))),
                None,
                "roots {program_files:?} / {system_root:?} must be rejected"
            );
        }
        // One bad root drops only its own entry; the valid one remains.
        let path = default_ps_module_path(Some(os("relative")), Some(os("C:\\Windows")))
            .expect("valid SystemRoot remains");
        let parts: Vec<_> = path
            .to_string_lossy()
            .split(';')
            .map(str::to_owned)
            .collect();
        assert_eq!(parts.len(), 1);
        assert!(parts[0].contains("System32"));
        let path = default_ps_module_path(Some(os("")), Some(os("C:/Windows")))
            .expect("forward-slash drive root is absolute");
        assert_eq!(path.to_string_lossy().split(';').count(), 1);
    }

    #[test]
    fn default_ps_module_path_accepts_unc_and_native_absolute_roots() {
        // Issue #435: UNC roots are absolute, and so is a native
        // absolute root on the platform running the test.
        let os = std::ffi::OsStr::new;
        let path = default_ps_module_path(
            Some(os("\\\\fileserver\\share\\Program Files")),
            Some(os("C:\\Windows")),
        )
        .expect("UNC and drive roots are absolute");
        let parts: Vec<_> = path
            .to_string_lossy()
            .split(';')
            .map(str::to_owned)
            .collect();
        assert_eq!(parts.len(), 2);
        let first = parts[0].replace('\\', "/");
        assert!(
            first.contains("fileserver/share/Program Files/WindowsPowerShell/Modules"),
            "UNC entry kept verbatim: {first}"
        );
        let native_root = if cfg!(windows) {
            "D:\\NativeRoot"
        } else {
            "/native-root"
        };
        let path = default_ps_module_path(Some(os(native_root)), None)
            .expect("native absolute root is accepted");
        assert_eq!(path.to_string_lossy().split(';').count(), 1);
    }

    #[test]
    fn default_ps_module_path_drops_unjoinable_entry_keeps_the_rest() {
        // Issue #435: an entry containing a quote (or the `;`
        // separator) cannot be represented in the joined value; it is
        // dropped alone instead of silently losing the whole
        // synthesized PSModulePath.
        let os = std::ffi::OsStr::new;
        let path = default_ps_module_path(Some(os("C:\\Bad\"Quote")), Some(os("C:\\Windows")))
            .expect("valid SystemRoot entry survives");
        let parts: Vec<_> = path
            .to_string_lossy()
            .split(';')
            .map(str::to_owned)
            .collect();
        assert_eq!(parts.len(), 1);
        assert!(parts[0].contains("System32"));
        let path =
            default_ps_module_path(Some(os("C:\\Program Files")), Some(os("C:\\Bad;Semicolon")))
                .expect("valid ProgramFiles entry survives");
        let parts: Vec<_> = path
            .to_string_lossy()
            .split(';')
            .map(str::to_owned)
            .collect();
        assert_eq!(parts.len(), 1);
        assert!(parts[0].contains("Program Files"));
        // Both entries unjoinable: nothing representable remains.
        assert_eq!(
            default_ps_module_path(Some(os("C:\\Bad\"Quote")), Some(os("C:\\Bad;Semi"))),
            None
        );
    }

    #[test]
    fn ps_module_path_override_falls_back_only_without_inherited_value() {
        // Issue #436: Build/Trusted children kept only the inherited
        // PSModulePath, so a parent without one (service/script launch)
        // left verify scripts and the terminal with no core-module
        // autoload. They now fall back to the synthesized system
        // default when the inherited value is missing or empty, and
        // keep a real inherited value untouched; Restricted children
        // always get the synthesized default.
        let os = std::ffi::OsStr::new;
        let program_files = Some(os("C:\\Program Files"));
        let system_root = Some(os("C:\\Windows"));
        let synthesized =
            default_ps_module_path(program_files, system_root).expect("system locations present");
        for tier in [ChildEnvTier::Build, ChildEnvTier::Trusted] {
            assert_eq!(
                ps_module_path_override(tier, None, program_files, system_root),
                Some(synthesized.clone()),
                "{tier:?} without inherited value must fall back"
            );
            assert_eq!(
                ps_module_path_override(tier, Some(os("")), program_files, system_root),
                Some(synthesized.clone()),
                "{tier:?} with empty inherited value must fall back"
            );
            assert_eq!(
                ps_module_path_override(
                    tier,
                    Some(os("C:\\Users\\me\\Modules")),
                    program_files,
                    system_root,
                ),
                None,
                "{tier:?} must keep a non-empty inherited value"
            );
        }
        assert_eq!(
            ps_module_path_override(
                ChildEnvTier::Restricted,
                Some(os("C:\\Users\\me\\Modules")),
                program_files,
                system_root,
            ),
            Some(synthesized),
            "Restricted must never keep the inherited value"
        );
        // No usable OS roots: nothing to fall back to, leave as-is.
        assert_eq!(
            ps_module_path_override(ChildEnvTier::Build, None, None, None),
            None
        );
    }

    #[test]
    fn display_path_strips_control_characters() {
        assert_eq!(display_path("a\nb\rc.txt"), "a\u{fffd}b\u{fffd}c.txt");
    }
}
