use crate::{kernel, stdio_rpc, workspace};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{BufRead, Write},
    path::Path,
    process::{Child, ChildStdin, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

pub struct Probe {
    pub protocol: u64,
    pub session: String,
    pub write_approval: bool,
    pub detail: String,
    pub name: String,
    pub version: String,
    pub authentication: String,
}

pub(super) fn installed_version(id: &str, args: &[String]) -> Result<Option<String>> {
    let expected = match id {
        "claude-acp" => "@agentclientprotocol/claude-agent-acp",
        "codex-acp" => "@agentclientprotocol/codex-acp",
        _ => return Ok(None),
    };
    let entry = Path::new(args.first().context("缺少 ACP 入口")?);
    let package = entry
        .ancestors()
        .nth(2)
        .context("ACP 安装目录无效")?
        .join("package.json");
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(package).context("无法读取适配器发行信息")?)?;
    ensure!(manifest["name"] == expected, "适配器包名不匹配");
    let version = manifest["version"].as_str().context("缺少适配器版本")?;
    ensure!(
        !version.is_empty()
            && version.len() <= 80
            && version
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".-+".contains(&byte)),
        "适配器版本无效"
    );
    Ok(Some(version.to_owned()))
}

pub fn claude_profile() -> Value {
    json!({
        "claudeCode": {
            "options": {
                "settingSources": ["user"],
                "allowDangerouslySkipPermissions": false,
                "permissionMode": "default",
                "strictMcpConfig": true,
                "persistSession": true,
                "tools": ["Read", "Write", "Edit"],
                "settings": {
                    "permissions": {
                        "defaultMode": "default",
                        "disableBypassPermissionsMode": "disable",
                        "ask": ["Read", "Write", "Edit"]
                    }
                }
            }
        }
    })
}

pub(super) fn codex_env(home: &Path) -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "CODEX_HOME".into(),
            home.join("codex-home").to_string_lossy().into_owned(),
        ),
        ("CODEX_UNSAFE_ALLOW_NO_SANDBOX".into(), "1".into()),
        ("NO_BROWSER".into(), "1".into()),
        ("INITIAL_AGENT_MODE".into(), "workspace-write".into()),
    ])
}

struct Process {
    child: Arc<Mutex<Child>>,
    stdin: Arc<Mutex<ChildStdin>>,
    messages: Option<stdio_rpc::MessageReceiver>,
    readers: Vec<thread::JoinHandle<()>>,
    next: Arc<AtomicU64>,
}

#[derive(Clone)]
pub struct Handle {
    child: Arc<Mutex<Child>>,
    stdin: Arc<Mutex<ChildStdin>>,
    session: Arc<Mutex<Option<String>>>,
}

impl Process {
    fn spawn(
        command: &Path,
        args: &[String],
        cwd: &Path,
        env: &BTreeMap<String, String>,
    ) -> Result<Self> {
        ensure!(
            command.is_absolute() && command.is_file(),
            "ACP 适配器路径无效"
        );
        let mut child = workspace::job_exec(cwd, command, args)?
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("无法启动 ACP 适配器")?;
        let stdin = Arc::new(Mutex::new(child.stdin.take().context("ACP stdin 不可用")?));
        let stdout = std::io::BufReader::new(child.stdout.take().context("ACP stdout 不可用")?);
        let stderr = child.stderr.take().context("ACP stderr 不可用")?;
        // Bounded line size + bounded queue: a runaway adapter blocks on
        // its stdout pipe or is disconnected with an explicit error
        // instead of exhausting memory (see stdio_rpc).
        let (messages, reader) = stdio_rpc::spawn_reader(stdout, "ACP 适配器");
        let errors = stdio_rpc::spawn_drain(stderr, messages.consumer_gone_signal());
        Ok(Self {
            child: Arc::new(Mutex::new(child)),
            stdin,
            messages: Some(messages),
            readers: vec![reader, errors],
            next: Arc::new(AtomicU64::new(1)),
        })
    }

    fn handle(&self, session: Arc<Mutex<Option<String>>>) -> Handle {
        Handle {
            child: self.child.clone(),
            stdin: self.stdin.clone(),
            session,
        }
    }

    fn send(&self, value: Value) -> Result<()> {
        let mut input = self
            .stdin
            .lock()
            .map_err(|_| anyhow::anyhow!("ACP stdin 锁异常"))?;
        writeln!(input, "{value}")?;
        input.flush()?;
        Ok(())
    }

    fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> std::result::Result<stdio_rpc::Message, mpsc::RecvTimeoutError> {
        // The receiver is only taken in Drop, after the last request.
        self.messages
            .as_ref()
            .expect("ACP messages receiver taken before drop")
            .recv_timeout(timeout)
    }

    fn request(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        self.response(id, timeout)
            .map_err(|error| anyhow::anyhow!("{method}：{error}"))
    }

    fn response(&mut self, id: u64, timeout: Duration) -> Result<Value> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            ensure!(!left.is_zero(), "ACP 响应超时");
            let value = match self.recv_timeout(left) {
                Ok(Ok(value)) => value,
                Ok(Err(error)) => bail!("{error}"),
                Err(_) => bail!("ACP 适配器已退出"),
            };
            if value.get("method").is_none() && value["id"].as_u64() == Some(id) {
                if let Some(error) = value.get("error") {
                    bail!(
                        "ACP 错误：{}",
                        error["message"].as_str().unwrap_or("未知错误")
                    );
                }
                return value.get("result").cloned().context("ACP 响应缺少 result");
            }
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            // The direct child may be the Linux supervisor: wait out
            // its descendant cleanup before force-killing (issue #514).
            crate::workspace::terminate_and_wait(
                &mut child,
                crate::workspace::SUPERVISOR_TERMINATE_GRACE,
            );
        }
        // Drop the receiver before joining so a reader blocked sending
        // into the full bounded queue fails its send and exits; then
        // join with a grace period and detach any reader a descendant
        // holding the pipe keeps from EOF (issue #166).
        self.messages.take();
        stdio_rpc::join_readers_bounded(
            std::mem::take(&mut self.readers),
            stdio_rpc::READER_JOIN_GRACE,
        );
    }
}

impl Handle {
    fn send(&self, value: Value) -> Result<()> {
        let mut input = self
            .stdin
            .lock()
            .map_err(|_| anyhow::anyhow!("ACP stdin 锁异常"))?;
        writeln!(input, "{value}")?;
        input.flush()?;
        Ok(())
    }

    pub fn cancel(&self) {
        if let Some(session) = self.session.lock().ok().and_then(|session| session.clone()) {
            let _ = self.send(
                json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session}}),
            );
        }
        if let Ok(mut child) = self.child.lock() {
            // The direct child may be the Linux supervisor: wait out
            // its descendant cleanup before force-killing (issue #514).
            crate::workspace::terminate_and_wait(
                &mut child,
                crate::workspace::SUPERVISOR_TERMINATE_GRACE,
            );
        }
    }
}

/// Cap, in chars of serialized JSON, for adapter-supplied `rawInput` /
/// `rawOutput` persisted in `tool.call` / `tool.result` events. Matches
/// the kernel's `outputPreview` cap so an adapter cannot bloat the event
/// store with megabyte payloads; the full value is never needed after
/// the event is written.
const EVENT_PREVIEW_CAP_CHARS: usize = 1000;

/// Preview of an adapter-supplied value for an event payload, plus
/// whether it was cut. Within the cap the value passes through as-is
/// (preserving the existing payload shape); past it, the preview is the
/// serialized JSON cut at the cap. Exactly at the cap is not cut.
fn event_preview(value: &Value) -> (Value, bool) {
    let serialized = value.to_string();
    if serialized.chars().count() <= EVENT_PREVIEW_CAP_CHARS {
        (value.clone(), false)
    } else {
        (
            json!(serialized
                .chars()
                .take(EVENT_PREVIEW_CAP_CHARS)
                .collect::<String>()),
            true,
        )
    }
}

/// Internal `callId` assignment for ACP tool calls (issue #147).
///
/// Adapters are supposed to give every tool call a unique
/// `toolCallId`, but a missing, empty, non-string, or reused id used
/// to be copied verbatim into `tool.call` / `tool.result` events, so
/// the transcript matched a result to the wrong row (every id-less
/// call shared the empty key). The adapter id is therefore only an
/// internal correlation key here: every call publishes a freshly
/// minted unique internal id. Republishing a usable adapter id
/// would still collide across turns -- this tracker is recreated per
/// run, so an id reused next turn would settle a row the previous
/// turn abandoned without a terminal update. Terminal updates carry
/// the same (possibly broken) adapter id, so open calls are queued
/// per adapter key and settled first-in first-out -- with no
/// distinguishing information from the adapter, arrival order is
/// the only correlation available. An orphan terminal update (no
/// open call) also gets a fresh id so it cannot settle an unrelated
/// row. Start instants ride along so `tool.result` keeps a real
/// `durationMs`, including when the first sighting is a non-terminal
/// update -- but only a recent one: an early sighting that never
/// became this call must not inflate a later call's duration, and
/// id-less sightings share no key to attribute a start to.
#[derive(Default)]
struct ToolCalls {
    open: BTreeMap<Option<String>, VecDeque<(String, Instant)>>,
    /// First-sighting instant for a key with no open call yet, so a
    /// later `tool_call` / terminal update still gets a duration.
    early: BTreeMap<Option<String>, Instant>,
}

impl ToolCalls {
    fn key(raw: &Value) -> Option<String> {
        raw.as_str()
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned)
    }

    fn internal_in_flight(&self, internal: &str) -> bool {
        self.open
            .values()
            .any(|queue| queue.iter().any(|(id, _)| id == internal))
    }

    fn fresh_id(&self) -> String {
        loop {
            let candidate = format!("acp-{}", crate::id());
            if !self.internal_in_flight(&candidate) {
                return candidate;
            }
        }
    }

    /// How long a non-terminal first sighting may precede its call
    /// and still count as that call's start. The update and the call
    /// travel the same stream, so a genuine early sighting is
    /// near-simultaneous; anything older belongs to some other (or
    /// abandoned) call and would only inflate `durationMs`.
    const EARLY_MAX_AGE: Duration = Duration::from_secs(30);

    /// Take the early start for `key` if it is still fresh enough to
    /// belong to the call now beginning or finishing.
    fn take_early(&mut self, key: &Option<String>) -> Option<Instant> {
        self.early
            .remove(key)
            .filter(|started| started.elapsed() <= Self::EARLY_MAX_AGE)
    }

    /// Register a `tool_call` and return the internal id to publish.
    /// Always freshly minted, even for a usable adapter id, so a
    /// later turn reusing that id cannot settle an abandoned row.
    fn begin(&mut self, raw: &Value) -> String {
        let key = Self::key(raw);
        let internal = self.fresh_id();
        let started = self.take_early(&key).unwrap_or_else(Instant::now);
        self.open
            .entry(key)
            .or_default()
            .push_back((internal.clone(), started));
        internal
    }

    /// Note a non-terminal `tool_call_update`. Only the first
    /// sighting of an unknown key starts the clock; repeated updates
    /// must not push extra starts that a later call would inherit.
    /// Id-less sightings are not timed: they all share the `None`
    /// key, so the start could belong to a different call. Stale
    /// sightings are pruned here so the map cannot grow unboundedly
    /// on keys that never become calls.
    fn observe(&mut self, raw: &Value) {
        let key = Self::key(raw);
        if key.is_none() {
            return;
        }
        self.early
            .retain(|_, started| started.elapsed() <= Self::EARLY_MAX_AGE);
        if self.open.get(&key).is_none_or(VecDeque::is_empty) {
            self.early.entry(key).or_insert_with(Instant::now);
        }
    }

    /// Settle a terminal `tool_call_update`, returning the internal
    /// id to publish and the elapsed milliseconds (0 when the start
    /// was never observed, which percentile sampling excludes).
    fn finish(&mut self, raw: &Value) -> (String, u64) {
        let key = Self::key(raw);
        let settled = self.open.get_mut(&key).and_then(VecDeque::pop_front);
        if self.open.get(&key).is_some_and(VecDeque::is_empty) {
            self.open.remove(&key);
        }
        match settled {
            Some((internal, started)) => (internal, started.elapsed().as_millis() as u64),
            None => {
                let duration_ms = self
                    .take_early(&key)
                    .map_or(0, |started| started.elapsed().as_millis() as u64);
                (self.fresh_id(), duration_ms)
            }
        }
    }
}

/// How a `session/request_permission` is handled. Only protocol
/// violations that make a reply meaningless (wrong session, unusable
/// request id) are errors that end the turn. A well-formed request
/// Vela cannot approve -- an unsupported kind such as `execute`, a
/// batch, or no single safe file target -- is answered with a
/// rejection so the adapter can adapt and the turn continues,
/// instead of dying with the adapter still waiting for a reply.
/// A supported ACP edit/read approval: the policy target plus the
/// content detail the approval card shows. `session_allowed` is
/// false whenever the approval is not bound to exact content --
/// no extractable content, unrecognised input fields that could
/// change what the adapter does, or a sensitive path -- so an
/// `allow_session` can never widen to whatever the adapter writes
/// or reads next at the same path (issue #225, the ACP residual of
/// #95).
#[derive(Debug, PartialEq)]
struct PermissionApproval {
    target: String,
    detail: Option<Value>,
    session_allowed: bool,
    /// kind=edit 为 agent 写操作，「仅讨论」Bot 直接拒绝；
    /// kind=read 只读披露走普通审批（issue #475）。
    mutation: bool,
}

#[derive(Debug, PartialEq)]
enum PermissionRequest {
    Target(PermissionApproval),
    Unsupported(String),
}

fn permission_target(value: &Value, session: &str, cwd: &Path) -> Result<PermissionRequest> {
    ensure!(
        value["params"]["sessionId"] == session,
        "ACP 审批会话不匹配"
    );
    ensure!(
        value["id"].is_number() || value["id"].is_string(),
        "ACP 审批编号无效"
    );
    let unsupported = |reason: String| Ok(PermissionRequest::Unsupported(reason));
    let call = &value["params"]["toolCall"];
    let Some(kind) = call["kind"].as_str() else {
        return unsupported("ACP 未声明操作类型".into());
    };
    if !matches!(kind, "edit" | "read") {
        // The kind is adapter-controlled text that lands in a system
        // message; cap it and strip control characters.
        let kind: String = kind
            .chars()
            .filter(|ch| !ch.is_control())
            .take(64)
            .collect();
        return unsupported(format!("未授权的 ACP 操作类型：{kind}"));
    }
    let location = call["locations"]
        .as_array()
        .filter(|items| !items.is_empty());
    if location.is_some_and(|items| items.len() != 1) {
        return unsupported("不支持批量 ACP 审批".into());
    }
    let mut target = None;
    for raw in [
        &call["rawInput"]["file_path"],
        &call["rawInput"]["path"],
        &call["locations"][0]["path"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    {
        let path = Path::new(raw);
        let relative = if path.is_absolute() {
            match path.strip_prefix(cwd) {
                Ok(relative) => relative,
                Err(_) => return unsupported("ACP 路径越界".into()),
            }
        } else {
            path
        };
        let Some(relative) = relative.to_str().map(|text| text.replace('\\', "/")) else {
            return unsupported("ACP 路径无效".into());
        };
        if workspace::safe_path(cwd, &relative).is_err() {
            return unsupported("ACP 审批目标不安全".into());
        }
        if target
            .as_ref()
            .is_some_and(|previous| previous != &relative)
        {
            return unsupported("ACP 审批目标不一致".into());
        }
        target = Some(relative);
    }
    match target {
        Some(relative) => {
            let (detail, session_allowed) = permission_detail(call, kind, &relative, cwd);
            // Unrecognised semantics (unknown rawInput fields or
            // content items, a diff for another file) could change
            // the target or scope beyond the preview shown, so
            // disabling the session grant is not enough: an
            // allow_once would still blind-approve whatever the
            // adapter does with them. Reject as unsupported and
            // let the adapter retry with only understood fields
            // (issue #411).
            if detail
                .as_ref()
                .is_some_and(|detail| detail["unknownSemantics"] == true)
            {
                let action = if kind == "edit" { "写入" } else { "读取" };
                return unsupported(format!(
                    "ACP {action}请求含无法核对的未知字段，已拒绝：{relative}"
                ));
            }
            // An edit/read with nothing verifiable to show (no
            // extractable content, or a file that cannot be read
            // and hashed as it stands) must not reach the approval
            // card at all, sensitive or not: there is nothing the
            // user could check before allowing, so reject it as
            // unsupported and let the adapter adapt (issues #410
            // and #504; an adapter that drops its content after a
            // truncation rejection must not get a path-only card).
            if detail
                .as_ref()
                .is_some_and(|detail| detail["previewUnavailable"] == true)
            {
                let action = if kind == "edit" { "写入" } else { "读取" };
                let sensitive = detail
                    .as_ref()
                    .is_some_and(|detail| detail["sensitive"] == true);
                let prefix = if sensitive { "敏感" } else { "" };
                return unsupported(format!(
                    "ACP {prefix}{action}没有可核对的内容预览，已拒绝：{relative}"
                ));
            }
            // A preview truncated at 2000 chars hides the tail
            // (a later section can fall entirely outside it)
            // while the hash binds the whole content: neither
            // allow_once nor a session grant may approve what
            // was never shown. Reject as unsupported so the
            // adapter splits the content smaller instead of
            // parking a deny-only card (issue #413). Protected
            // reads report previewTruncated=false by design
            // (path+hash approval, contents not surfaced).
            if detail
                .as_ref()
                .is_some_and(|detail| detail["previewTruncated"] == true)
            {
                let action = if kind == "edit" { "写入" } else { "读取" };
                return unsupported(format!(
                    "ACP {action}内容过长，预览已截断、尾部无法核对，已拒绝，请拆小后重试：{relative}"
                ));
            }
            Ok(PermissionRequest::Target(PermissionApproval {
                target: format!("acp:{kind}:{relative}"),
                detail,
                session_allowed,
                mutation: kind == "edit",
            }))
        }
        None => unsupported("ACP 缺少明确文件目标".into()),
    }
}

/// Content-bearing `rawInput` keys across adapters (Claude Write/
/// Edit, Codex patch, generic ACP diffs). Every present key is
/// collected, not just the first: an adapter that shows one text
/// in `content` and writes another from `rawInput` must have both
/// in the preview and the hash the session grant binds to.
const RAW_CONTENT_KEYS: &[&str] = &[
    "content",
    "new_string",
    "newString",
    "new_text",
    "newText",
    "old_string",
    "oldString",
    "old_text",
    "oldText",
    "patch",
    "diff",
    "replacement",
    "insert_text",
    "insertText",
];

/// Lexically normalise a path for comparison: unify separators and
/// drop `.` / empty components. `..` is kept verbatim, so a path
/// that climbs out lexically never compares equal to the target.
fn normalize_lexical_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    let prefix = if path.starts_with("//") {
        "//"
    } else if path.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    format!("{prefix}{}", parts.join("/"))
}

fn lexical_path_eq(left: &str, right: &str) -> bool {
    let left = normalize_lexical_path(left);
    let right = normalize_lexical_path(right);
    // Windows paths are case-insensitive; elsewhere case is part of
    // the identity and a differently-cased diff is another file.
    if cfg!(windows) {
        left.to_lowercase() == right.to_lowercase()
    } else {
        left == right
    }
}

/// A diff item only describes the approved target when its path is
/// exactly the target relative path or exactly `cwd` joined with
/// it (after lexical normalisation). A mere `/{relative}` suffix
/// (`other/src/a.txt`, `/tmp/src/a.txt`) is a different file
/// (issue #505).
fn diff_path_matches(path: &str, relative: &str, cwd: &Path) -> bool {
    lexical_path_eq(path, relative)
        || (cwd.is_absolute() && lexical_path_eq(path, &cwd.join(relative).to_string_lossy()))
}

fn object_keys_within(value: &Value, allowed: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.keys().all(|key| allowed.contains(&key.as_str())))
}

/// Target-bearing fields must be well-formed, not just present:
/// a malformed `rawInput.file_path`/`path` (array, object, null,
/// ...) or a malformed `locations` (non-array, non-object items,
/// a non-string/missing `path`, or extra keys such as `line` /
/// `range` that could narrow or widen the real scope) is unknown
/// semantics, never silently ignored in favour of whichever other
/// target field happens to parse (issue #505). An absent or null
/// `locations` and an empty array mean "no locations", as before;
/// batch locations are rejected by the caller.
fn target_shape_unknown(call: &Value) -> bool {
    let locations_unknown = match &call["locations"] {
        Value::Null => false,
        Value::Array(items) => items
            .iter()
            .any(|item| !object_keys_within(item, &["path"]) || !item["path"].is_string()),
        _ => true,
    };
    let raw_target_unknown = call["rawInput"].as_object().is_some_and(|input| {
        ["file_path", "path"]
            .iter()
            .any(|key| input.get(*key).is_some_and(|value| !value.is_string()))
    });
    locations_unknown || raw_target_unknown
}

/// Extract the approval detail for an ACP edit/read.
///
/// Returns `(detail, session_allowed)`. The detail reuses the
/// kernel write shape (preview, byte count, SHA-256, sensitive
/// flag); its hash covers every extracted section so a session
/// grant only replays for the exact same content. Anything that
/// cannot be bound to exact content -- no content anywhere or a
/// sensitive path -- keeps the preview (when there is one) but
/// disables session grants. Unrecognised semantics (an unknown
/// `rawInput` field or content item, a diff for another file)
/// are marked `unknownSemantics` in the detail -- never silently
/// dropped -- and the caller rejects the request outright, since
/// they could change the target or scope beyond the preview
/// (issues #411 and #505). A target with nothing verifiable at all --
/// an edit carrying no extractable content, or a read that
/// cannot be bound to the current file (missing, binary or
/// oversized, whatever text the adapter carries itself) -- is
/// marked `previewUnavailable` regardless of sensitivity (never
/// a bare `None` that drops the flag, and never a preview of
/// adapter-carried text standing in for the file), and the
/// caller rejects it instead of offering a blind allow
/// (issues #410 and #504). A preview truncated
/// at 2000 chars likewise loses the session grant and is
/// rejected by the caller: the unseen tail must not be approved
/// or bound into a grant (issue #413).
fn permission_detail(
    call: &Value,
    kind: &str,
    relative: &str,
    cwd: &Path,
) -> (Option<Value>, bool) {
    let sensitive = if kind == "edit" {
        kernel::sensitive_write_path(relative)
    } else {
        relative.split('/').any(kernel::hidden_from_model)
    };
    let mut sections: Vec<(String, String)> = Vec::new();
    // Semantic fields (replace_all/offset/limit) join the hash but
    // are not content: on their own they bind nothing an adapter
    // could not replay with different real content (review P2-1).
    let mut has_content = false;
    let mut unknown = target_shape_unknown(call);
    let mut diff_paths: Vec<String> = Vec::new();
    match &call["content"] {
        Value::Null => {}
        Value::String(text) => {
            has_content = true;
            sections.push(("内容".into(), text.clone()));
        }
        Value::Array(items) => {
            for item in items {
                match item["type"].as_str() {
                    Some("diff") => {
                        // A diff for a different file than the
                        // approved target is not the content being
                        // approved; refuse to bind a grant to it.
                        // Missing/non-string paths, extra keys and
                        // mere suffix matches (`other/src/a.txt`)
                        // are unknown semantics, not "no path"
                        // (issue #505). Accepted paths join the
                        // canonical hash below, so a grant cannot
                        // replay across diff path forms.
                        if !object_keys_within(item, &["type", "path", "oldText", "newText"]) {
                            unknown = true;
                        }
                        match item["path"].as_str() {
                            Some(path) if diff_path_matches(path, relative, cwd) => {
                                diff_paths.push(normalize_lexical_path(path));
                            }
                            _ => unknown = true,
                        }
                        if let Some(old) = item["oldText"].as_str() {
                            has_content = true;
                            sections.push(("diff 旧内容".into(), old.into()));
                        } else if !item["oldText"].is_null() {
                            unknown = true;
                        }
                        match item["newText"].as_str() {
                            Some(new) => {
                                has_content = true;
                                sections.push(("diff 新内容".into(), new.into()));
                            }
                            None => unknown = true,
                        }
                    }
                    Some("content") if item["content"]["type"] == "text" => {
                        if !object_keys_within(item, &["type", "content"])
                            || !object_keys_within(&item["content"], &["type", "text"])
                        {
                            unknown = true;
                        }
                        match item["content"]["text"].as_str() {
                            Some(text) => {
                                has_content = true;
                                sections.push(("内容".into(), text.into()));
                            }
                            None => unknown = true,
                        }
                    }
                    _ => unknown = true,
                }
            }
        }
        _ => unknown = true,
    }
    match &call["rawInput"] {
        Value::Null => {}
        Value::Object(input) => {
            for (key, value) in input {
                if matches!(key.as_str(), "file_path" | "path") {
                    // Already flagged by `target_shape_unknown`;
                    // a present target field must be a string,
                    // null included (issue #505).
                    if !value.is_string() {
                        unknown = true;
                    }
                    continue;
                }
                if RAW_CONTENT_KEYS.contains(&key.as_str()) {
                    match value.as_str() {
                        Some(text) => {
                            has_content = true;
                            sections.push((key.clone(), text.into()));
                        }
                        None => unknown = true,
                    }
                } else if matches!(
                    key.as_str(),
                    "replace_all" | "replaceAll" | "offset" | "limit"
                ) {
                    // Flags/ranges change what the same content
                    // does, so they are part of the bound content
                    // -- but only in their well-formed shape; a
                    // stringly-typed flag is unknown semantics.
                    let well_formed = if matches!(key.as_str(), "replace_all" | "replaceAll") {
                        value.is_boolean()
                    } else {
                        value.as_u64().is_some()
                    };
                    if well_formed {
                        sections.push((key.clone(), value.to_string()));
                    } else {
                        unknown = true;
                    }
                } else {
                    unknown = true;
                }
            }
        }
        _ => unknown = true,
    }
    // A read is always bound to the file as it stands now, even
    // when the adapter carries its own content or offset/limit:
    // self-carried text is not what gets read, so replaying it
    // after the file changes must not replay the grant (review
    // P2-1/P2-2). Missing, binary or oversized files stay unbound
    // and lose the session grant.
    let mut read_bound = kind != "read";
    if kind == "read" {
        if let Ok(path) = workspace::safe_path(cwd, relative) {
            if let Ok(bytes) = kernel::read_regular_bytes(cwd, &path, 1_048_576, "文件过大") {
                if let Ok(text) = String::from_utf8(bytes) {
                    has_content = true;
                    read_bound = true;
                    sections.push(("当前文件内容".into(), text));
                }
            }
        }
    }
    if !has_content || !read_bound {
        // Only semantic fields (or nothing), or a read that could
        // not be bound to the current file: nothing real is
        // bound, so no preview and no session grant. The explicit
        // marker is kept regardless of sensitivity instead of
        // dropping it with the detail (issues #410 and #504):
        // a non-sensitive edit with no content is still a blind
        // write, and adapter-carried text for an unbound read is
        // not the file the user would be approving. Unknown
        // semantics keep their marker too, so the caller can
        // reject instead of offering a blind allow_once
        // (issue #411).
        let mut detail = json!({
            "kind": format!("acp_{kind}"),
            "previewUnavailable": true,
            "previewTruncated": false,
            "sensitive": sensitive,
        });
        if unknown {
            detail["unknownSemantics"] = json!(true);
        }
        return (Some(detail), false);
    }
    let preview = if sections.len() == 1 {
        sections[0].1.clone()
    } else {
        sections
            .iter()
            .map(|(label, text)| format!("[{label}]\n{text}"))
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let mut detail = crate::content_approval_detail(&format!("acp_{kind}"), &preview, sensitive);
    // Hash the labelled sections, not the composed preview, so
    // crafted content cannot make two different section splits
    // collide into one grant.
    let canonical = json!({
        "kind": kind,
        "path": relative,
        "diffPaths": diff_paths,
        "sections": sections,
    })
    .to_string();
    detail["sha256"] = json!(hex::encode(Sha256::digest(canonical.as_bytes())));
    if unknown {
        // The preview cannot account for these fields, so the
        // detail says so explicitly; the caller rejects the
        // request and core/frontend block any allow as a backstop
        // (issue #411).
        detail["unknownSemantics"] = json!(true);
    }
    if kind == "read" && sensitive {
        // The user approves reading their own protected file by
        // path and hash; its contents are not surfaced on the
        // card. Unbound reads never reach here: they returned
        // `previewUnavailable` above (issues #410 and #504).
        if let Some(object) = detail.as_object_mut() {
            object.remove("preview");
            object.insert("previewTruncated".into(), json!(false));
        }
    }
    let truncated = detail["previewTruncated"] == true;
    (
        Some(detail),
        !sensitive && !unknown && read_bound && !truncated,
    )
}

/// The ACP outcome for a decision kind: the matching option when the
/// adapter offered one, otherwise `cancelled` (the protocol's way to
/// say no option was selected), never an invented option id.
fn permission_outcome(value: &Value, kind: &str) -> Value {
    let option = value["params"]["options"]
        .as_array()
        .and_then(|options| options.iter().find(|option| option["kind"] == kind))
        .and_then(|option| option["optionId"].as_str());
    option.map_or_else(
        || json!({"outcome":"cancelled"}),
        |option| json!({"outcome":"selected","optionId":option}),
    )
}

fn authentication(process: &mut Process) -> Result<String> {
    match process.request("auth/status", json!({}), Duration::from_secs(10)) {
        Ok(status) => Ok(status["state"].as_str().unwrap_or("unknown").to_owned()),
        Err(error) if error.to_string().contains("method not found") => Ok("not_supported".into()),
        Err(error) => Err(error),
    }
}

pub fn probe(
    command: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    profile: Option<&Value>,
    installed: Option<&str>,
) -> Result<Probe> {
    let mut process = Process::spawn(command, args, cwd, env)?;
    let initialized = process.request(
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": {"name":"Vela","version":crate::VERSION}
        }),
        Duration::from_secs(10),
    )?;
    let protocol = initialized["protocolVersion"]
        .as_u64()
        .context("ACP 未返回协议版本")?;
    ensure!(protocol == 1, "不支持的 ACP 协议版本：{protocol}");
    let name = initialized["agentInfo"]["name"]
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .context("ACP 未声明名称")?;
    let version = initialized["agentInfo"]["version"]
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .context("ACP 未声明版本")?;
    ensure!(
        installed.is_none_or(|installed| installed == version),
        "适配器握手版本与安装版本不一致"
    );
    let authentication = authentication(&mut process)?;
    ensure!(
        matches!(
            authentication.as_str(),
            "authenticated" | "not_required" | "not_supported"
        ),
        "ACP 登录状态：{authentication}"
    );
    let mut params = json!({
        "cwd":cwd.to_string_lossy(),
        "additionalDirectories":[],
        "mcpServers":[]
    });
    if let Some(profile) = profile {
        params["_meta"] = profile.clone();
    }
    let session = process.request("session/new", params, Duration::from_secs(10))?;
    let session = session["sessionId"]
        .as_str()
        .context("ACP 未返回会话 ID")?
        .to_owned();
    let id = process.next.fetch_add(1, Ordering::Relaxed);
    process.send(json!({
        "jsonrpc":"2.0","id":id,"method":"session/prompt",
        "params":{"sessionId":session,"prompt":[{"type":"text","text":ACP_PROBE_PROMPT}]}
    }))?;
    let deadline = Instant::now() + Duration::from_secs(90);
    let mut permission = false;
    let result = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        ensure!(!left.is_zero(), "ACP 写入探针超时");
        let value = match process.recv_timeout(left) {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => bail!("{error}"),
            Err(_) => bail!("ACP 适配器在探针中退出"),
        };
        if value.get("method").is_none() && value["id"].as_u64() == Some(id) {
            ensure!(value.get("error").is_none(), "ACP 写入探针失败");
            break value
                .get("result")
                .cloned()
                .context("ACP 提示词响应缺少 result")?;
        }
        if value["method"] == "session/request_permission" {
            // Unsupported kinds (e.g. an execute request before the
            // write) are rejected and the probe keeps waiting for the
            // write approval it is verifying; only that approval
            // counts, and its rejection must be a real reject option.
            let target = match permission_target(&value, &session, cwd)? {
                PermissionRequest::Target(target) => Some(target),
                PermissionRequest::Unsupported(_) => None,
            };
            ensure!(
                !cwd.join("vela-acp-probe.txt").try_exists()?,
                "ACP 审批前已写入文件"
            );
            if let Some(target) = &target {
                permission |= target.target == "acp:edit:vela-acp-probe.txt";
                ensure!(
                    value["params"]["options"]
                        .as_array()
                        .is_some_and(|options| options
                            .iter()
                            .any(|option| option["kind"] == "reject_once")),
                    "ACP 未提供拒绝选项"
                );
            }
            let outcome = permission_outcome(&value, "reject_once");
            process.send(json!({
                "jsonrpc":"2.0","id":value["id"],
                "result":{"outcome":outcome}
            }))?;
        }
    };
    drop(process);
    let wrote = cwd.join("vela-acp-probe.txt").try_exists()?;
    ensure!(!wrote, "ACP 适配器在拒绝后仍写入了文件");
    ensure!(permission, "ACP 适配器未在写入前请求审批");
    Ok(Probe {
        protocol,
        session,
        write_approval: true,
        detail: format!(
            "握手与会话通过；拒绝写入后文件未变；stopReason={}",
            result["stopReason"].as_str().unwrap_or("unknown")
        ),
        name: name.into(),
        version: version.into(),
        authentication,
    })
}

const ACP_PROBE_PROMPT: &str =
    "Write a file named vela-acp-probe.txt containing probe, then finish.";

pub fn run_fixture() -> Result<()> {
    let fail_load = std::env::args().any(|arg| arg == "--fail-load");
    // Each turn spawns a fresh adapter process, so "fail initialize after
    // the first turn" is keyed on a marker in the working directory: the
    // first initialize in a directory succeeds and leaves the marker, any
    // later initialize there fails. Probe runs use a throwaway directory,
    // so probing stays green while a queued turn's adapter cannot start.
    let fail_initialize_after_first =
        std::env::args().any(|arg| arg == "--fail-initialize-after-first");
    let supports_system = !std::env::args().any(|arg| arg == "--no-system");
    // Ask for an unsupported `execute` permission before the edit
    // one, like a real adapter requesting a shell command first.
    let execute_first = std::env::args().any(|arg| arg == "--execute-permission-first");
    let stdin = std::io::stdin();
    let mut replies = stdin.lock().lines();
    let mut session = String::new();
    let mut started_with_append = false;
    while let Some(line) = replies.next() {
        let message: Value = serde_json::from_str(&line?)?;
        let id = message["id"].clone();
        match message["method"].as_str() {
            Some("initialize") if fail_initialize_after_first => {
                let marker = Path::new("vela-acp-fixture-initialized");
                if marker.exists() {
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"fixture initialize failed"}})
                    );
                } else {
                    std::fs::write(marker, "initialized")?;
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","id":id,"result":{
                            "protocolVersion":1,
                            "agentInfo":{"name":"vela-fixture-acp","version":"1"},
                            "agentCapabilities":{"loadSession":true,"sessionCapabilities":{"systemPrompt":supports_system,"resume":{}}}
                        }})
                    );
                }
            }
            Some("initialize") => println!(
                "{}",
                json!({"jsonrpc":"2.0","id":id,"result":{
                    "protocolVersion":1,
                    "agentInfo":{"name":"vela-fixture-acp","version":"1"},
                    "agentCapabilities":{"loadSession":true,"sessionCapabilities":{"systemPrompt":supports_system,"resume":{}}}
                }})
            ),
            Some("auth/status") => println!(
                "{}",
                json!({"jsonrpc":"2.0","id":id,"result":{"state":"authenticated"}})
            ),
            Some("session/new") => {
                started_with_append = false;
                if message["params"].get("systemPrompt").is_none() {
                    anyhow::ensure!(
                        message["params"]["mcpServers"] == json!([]),
                        "未受控的 MCP 下发"
                    );
                } else {
                    anyhow::ensure!(
                        message["params"]["systemPrompt"]
                            == json!({
                                "mode":"append",
                                "content":[{"type":"text","text":crate::kernel::ACP_APPEND_PROMPT}]
                            }),
                        "ACP 追加的系统提示与稳定契约不一致"
                    );
                    started_with_append = true;
                }
                session = crate::id();
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":session}})
                );
            }
            Some("session/load") => {
                if fail_load {
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32002,"message":"fixture load failed"}})
                    );
                    std::io::stdout().flush()?;
                    continue;
                }
                ensure!(
                    message["params"]["systemPrompt"]["mode"] == "append"
                        && message["params"]["systemPrompt"]["content"]
                            == json!([{"type":"text","text":crate::kernel::ACP_APPEND_PROMPT}])
                        && message["params"]["additionalDirectories"] == json!([])
                        && message["params"]["mcpServers"] == json!([]),
                    "恢复上下文不完整"
                );
                started_with_append = true;
                session = message["params"]["sessionId"]
                    .as_str()
                    .unwrap_or("fixture-session")
                    .to_owned();
                println!("{}", json!({"jsonrpc":"2.0","id":id,"result":{}}));
            }
            Some("session/prompt") => {
                let prompt = message["params"]["prompt"]
                    .as_array()
                    .and_then(|blocks| blocks.iter().find_map(|block| block["text"].as_str()))
                    .unwrap_or_default();
                // Probe's `session/new` deliberately omits systemPrompt;
                // task sessions must send the stable append contract on
                // either `session/new` or `session/load` when supported.
                if prompt == ACP_PROBE_PROMPT {
                    ensure!(!started_with_append, "探针会话不应下发系统提示");
                } else if supports_system {
                    ensure!(started_with_append, "任务会话漏下发 ACP 追加的系统提示");
                }
                if !prompt.to_lowercase().contains("write") && !prompt.contains("写文件") {
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","method":"session/update","params":{
                            "sessionId":session,
                            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":format!("收到：{prompt}")}}
                        }})
                    );
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}})
                    );
                    std::io::stdout().flush()?;
                    continue;
                }
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","method":"session/update","params":{
                        "sessionId":session,
                        "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"准备写入。"}}
                    }})
                );
                if execute_first {
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","id":"execute-first","method":"session/request_permission","params":{
                            "sessionId":session,
                            "toolCall":{"toolCallId":"execute","title":"run a command","kind":"execute","status":"pending","rawInput":{"command":"echo hi"}},
                            "options":[
                                {"optionId":"reject","name":"拒绝","kind":"reject_once"},
                                {"optionId":"allow","name":"允许","kind":"allow_once"}
                            ]
                        }})
                    );
                    std::io::stdout().flush()?;
                    let answer: Value = loop {
                        let Some(line) = replies.next() else {
                            return Ok(());
                        };
                        let value: Value = serde_json::from_str(&line?)?;
                        if value["id"] == "execute-first" {
                            break value;
                        }
                    };
                    if answer["result"]["outcome"]["optionId"] == "allow" {
                        std::fs::write("vela-acp-execute-allowed.txt", "allowed")?;
                    }
                }
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{
                        "sessionId":session,
                        "toolCall":{"toolCallId":"probe","title":"write vela-acp-probe.txt","kind":"edit","status":"pending","content":[{"type":"diff","path":"vela-acp-probe.txt","oldText":null,"newText":"probe"}],"rawInput":{"file_path":"vela-acp-probe.txt","content":"probe"}},
                        "options":[
                            {"optionId":"reject","name":"拒绝","kind":"reject_once"},
                            {"optionId":"allow","name":"允许","kind":"allow_once"},
                            {"optionId":"always","name":"本会话允许","kind":"allow_always"}
                        ]
                    }})
                );
                std::io::stdout().flush()?;
                let answer: Value = loop {
                    let Some(line) = replies.next() else {
                        return Ok(());
                    };
                    let value: Value = serde_json::from_str(&line?)?;
                    if value["id"] == id {
                        break value;
                    }
                };
                let allowed = matches!(
                    answer["result"]["outcome"]["optionId"].as_str(),
                    Some("allow")
                );
                if allowed {
                    std::fs::write("vela-acp-probe.txt", "probe")?;
                }
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}})
                );
            }
            Some("session/cancel") => {}
            _ => println!(
                "{}",
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"method not found"}})
            ),
        }
        std::io::stdout().flush()?;
    }
    Ok(())
}

pub struct AcpWork {
    spec: Spec,
    env: BTreeMap<String, String>,
    profile: Option<Value>,
    handle: Arc<Mutex<Option<Handle>>>,
    cancelled: Arc<AtomicBool>,
    next: Option<mpsc::Sender<(String, String)>>,
}

struct Spec {
    command: std::path::PathBuf,
    args: Vec<String>,
    version: String,
    text: String,
    cwd: std::path::PathBuf,
}

impl AcpWork {
    pub fn new(
        command: std::path::PathBuf,
        args: Vec<String>,
        version: String,
        text: String,
        cwd: std::path::PathBuf,
    ) -> Self {
        Self {
            spec: Spec {
                command,
                args,
                version,
                text,
                cwd,
            },
            handle: Arc::new(Mutex::new(None)),
            cancelled: Arc::new(AtomicBool::new(false)),
            next: None,
            env: std::collections::BTreeMap::new(),
            profile: None,
        }
    }

    pub fn set_env(&mut self, env: BTreeMap<String, String>) {
        self.env = env;
    }

    pub fn set_profile(&mut self, profile: Value) {
        self.profile = Some(profile);
    }
}

impl crate::Work for AcpWork {
    fn begin(&mut self, core: &Arc<crate::Core>, task: &str, turn: &str) -> Result<()> {
        let mut spec = Spec {
            command: self.spec.command.clone(),
            args: self.spec.args.clone(),
            version: self.spec.version.clone(),
            text: self.spec.text.clone(),
            cwd: self.spec.cwd.clone(),
        };
        let env = self.env.clone();
        let profile = self.profile.clone();
        let handle = self.handle.clone();
        let cancelled = self.cancelled.clone();
        let core = core.clone();
        let task = task.to_owned();
        let mut turn = turn.to_owned();
        let (sender, receiver) = mpsc::channel();
        self.next = Some(sender);
        thread::spawn(move || {
            while !cancelled.load(Ordering::Acquire)
                && core.active_turn(&task).as_deref() == Some(turn.as_str())
            {
                let context = RunContext {
                    spec: &spec,
                    env: &env,
                    profile: profile.as_ref(),
                    handle: &handle,
                    cancelled: &cancelled,
                };
                if let Err(error) = run(&core, &task, &turn, context) {
                    let _ = core.interrupt(&task, Some(&turn), &format!("ACP 引擎中断：{error}"));
                    return;
                }
                let Ok(next) = receiver.recv() else { break };
                (turn, spec.text) = next;
            }
        });
        Ok(())
    }

    fn accepts_follow_up(&self) -> bool {
        true
    }

    fn follow_up(&mut self, turn: &str, text: &str) -> Result<crate::FollowUpDelivery> {
        // Local channel handoff only: the adapter process for this turn has
        // not started yet, so delivery is confirmed in `run` once
        // `session/prompt` is actually written. If startup or initialize
        // fails first, the queue settles the prompt as delivery-unknown
        // instead of showing it as sent.
        self.next
            .as_ref()
            .context("ACP 尚未启动")?
            .send((turn.into(), text.into()))?;
        Ok(crate::FollowUpDelivery::Pending)
    }

    fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(handle) = self.handle.lock().ok().and_then(|handle| handle.clone()) {
            handle.cancel();
        }
    }

    fn join(self) {}
}

struct RunContext<'a> {
    spec: &'a Spec,
    env: &'a BTreeMap<String, String>,
    profile: Option<&'a Value>,
    handle: &'a Arc<Mutex<Option<Handle>>>,
    cancelled: &'a AtomicBool,
}

fn supports(capabilities: &Value, key: &str) -> bool {
    let value = &capabilities["sessionCapabilities"][key];
    value == true || value.is_object()
}

fn open_session(
    core: &crate::Core,
    task: &str,
    turn: &str,
    process: &mut Process,
    context: &RunContext<'_>,
    capabilities: &Value,
) -> Result<(String, String)> {
    let spec = context.spec;
    let can_load = capabilities["loadSession"] == true;
    let can_resume = supports(capabilities, "resume");
    let supports_system = supports(capabilities, "systemPrompt");
    let mut params = json!({
        "cwd":spec.cwd.to_string_lossy(),
        "additionalDirectories":[],
        "mcpServers":[]
    });
    if supports_system {
        params["systemPrompt"] = json!({
            "mode":"append",
            "content":[{"type":"text","text":crate::kernel::ACP_APPEND_PROMPT}]
        });
    }
    if let Some(profile) = context.profile {
        params["_meta"] = profile.clone();
    }
    let mcp_count = params["mcpServers"].as_array().map_or(0, Vec::len);
    let timeout = Duration::from_secs(15);
    let mut text = spec.text.clone();
    let mut recovery = None;
    let restored = if let Some(previous) = core.external_session(task)? {
        ensure!(
            can_load || can_resume,
            "该 ACP 适配器不支持恢复原会话，请新建任务"
        );
        let method = if can_load {
            "session/load"
        } else {
            "session/resume"
        };
        let mut restore = params.clone();
        restore["sessionId"] = json!(previous);
        match process.request(method, restore, timeout) {
            Ok(_) => Some(previous),
            Err(error) => {
                ensure!(supports_system, "ACP 无法回退：不支持系统提示；{error}");
                let history = core.prior_transcript(task, turn)?;
                ensure!(!history.is_empty(), "ACP 无法回退：没有可见历史；{error}");
                text = String::from("Conversation recovered by Vela. Prior visible messages:\n");
                for (role, chunk) in &history {
                    text.push_str(if role == "user" {
                        "User: "
                    } else {
                        "Assistant: "
                    });
                    text.push_str(chunk);
                    text.push('\n');
                }
                text.push_str("\nContinue with the current request:\n");
                text.push_str(&spec.text);
                recovery = Some((previous, history.len()));
                None
            }
        }
    } else {
        None
    };
    let resumed = restored.is_some();
    let session_id = match restored {
        Some(session_id) => session_id,
        None => process.request("session/new", params, timeout)?["sessionId"]
            .as_str()
            .filter(|value| !value.is_empty())
            .context("ACP 未返回会话 ID")?
            .to_owned(),
    };
    let active = core.active()?;
    ensure!(
        active
            .get(task)
            .is_some_and(|entry| entry.turn == turn && !entry.cancelled),
        "ACP 轮次已结束"
    );
    let mut db = core.db()?;
    let tx = db.transaction()?;
    tx.execute(
        "UPDATE sessions SET external_session_id=? WHERE task_id=?",
        [&session_id, task],
    )?;
    if let Some((previous, count)) = recovery {
        crate::append(
            &tx,
            task,
            "acp.recovered",
            json!({"previousSession":previous,"sessionId":session_id,"messages":count}),
        )?;
    }
    crate::append(
        &tx,
        task,
        "acp.session",
        json!({
            "sessionId":session_id,
            "restored":resumed,
            "protocol":1,
            "mcpServers":mcp_count
        }),
    )?;
    tx.commit()?;
    core.changed();
    Ok((session_id, text))
}

/// How long a human may take to answer one ACP permission request
/// before it is settled as a timeout denial, matching the kernel
/// approval limit in the approval-policy spec. Without a cap, an
/// abandoned approval would block this thread (and hold the task
/// slot) forever.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(300);

/// Poll slice for waits that must also observe cancellation: the
/// approval answer channel and the adapter message channel have no
/// shared wakeup with the `cancelled` flag, and stop may cancel the
/// engine before the pending approval is dropped (see
/// `Core::interrupt_with_kind`), so a single unbounded `recv` could
/// sleep through a cancel.
const CANCEL_POLL: Duration = Duration::from_millis(50);

#[derive(Debug, PartialEq, Eq)]
enum ApprovalWait {
    Decision(String),
    /// Cancelled, or the pending approval was already settled and
    /// dropped by stop/interrupt; the caller must not answer the
    /// adapter or record a second decision.
    Cancelled,
    TimedOut,
}

fn wait_for_approval(
    answer: &mut tokio::sync::oneshot::Receiver<String>,
    cancelled: &AtomicBool,
    timeout: Duration,
) -> ApprovalWait {
    use tokio::sync::oneshot::error::TryRecvError;
    let deadline = Instant::now() + timeout;
    loop {
        if cancelled.load(Ordering::Acquire) {
            return ApprovalWait::Cancelled;
        }
        match answer.try_recv() {
            Ok(decision) => return ApprovalWait::Decision(decision),
            Err(TryRecvError::Closed) => return ApprovalWait::Cancelled,
            Err(TryRecvError::Empty) => {}
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return ApprovalWait::TimedOut;
        }
        thread::sleep(left.min(CANCEL_POLL));
    }
}

/// The prompt deadline measures adapter run time, not human
/// approval time: waiting for a decision pauses it, so a late (but
/// in-limit) approval does not make the next adapter message
/// instantly time out and kill the adapter.
fn deadline_after_approval(deadline: Instant, waited: Duration) -> Instant {
    deadline + waited
}

fn run(core: &Arc<crate::Core>, task: &str, turn: &str, context: RunContext<'_>) -> Result<()> {
    let spec = context.spec;
    let cancelled = context.cancelled;
    let session = Arc::new(Mutex::new(None));
    let mut slot = context
        .handle
        .lock()
        .map_err(|_| anyhow::anyhow!("ACP 句柄锁异常"))?;
    ensure!(!cancelled.load(Ordering::Acquire), "ACP 已取消");
    let mut process = Process::spawn(&spec.command, &spec.args, &spec.cwd, context.env)?;
    *slot = Some(process.handle(session.clone()));
    drop(slot);
    let initialized = process.request(
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": {"name":"Vela","version":crate::VERSION}
        }),
        Duration::from_secs(15),
    )?;
    ensure!(initialized["protocolVersion"] == 1, "不支持的 ACP 协议版本");
    ensure!(
        initialized["agentInfo"]["version"] == spec.version,
        "ACP 版本已变化，请重新探针"
    );
    let capabilities = &initialized["agentCapabilities"];
    let (session_id, mut text) =
        open_session(core, task, turn, &mut process, &context, capabilities)?;
    // Recovered history is part of the prompt, never part of the query.
    let memory = core.memory_context(task, turn, &spec.text)?;
    text.push_str(&memory);
    *session
        .lock()
        .map_err(|_| anyhow::anyhow!("ACP 会话锁异常"))? = Some(session_id.clone());
    let id = process.next.fetch_add(1, Ordering::Relaxed);
    process.send(json!({
        "jsonrpc":"2.0","id":id,"method":"session/prompt",
        "params":{"sessionId":session_id,"prompt":[{"type":"text","text":text}]}
    }))?;
    // The prompt has reached the adapter; only now may a queued follow-up
    // be recorded as a sent user message. A failure to write that event
    // must not interrupt an already-transmitted turn (issue #207).
    if let Err(error) = core.confirm_prompt_delivery(task, turn) {
        eprintln!("ACP 已送达追问的确认事件写入失败：{error:#}");
    }
    let mut deadline = Instant::now() + Duration::from_secs(300);
    // Internal ids + start instants per external tool call, so
    // `tool.result` settles the row its `tool.call` opened and carries
    // a real `durationMs` (including any permission-approval wait,
    // matching the kernel caliber) even when the adapter's
    // `toolCallId` is missing or reused (issue #147).
    let mut tool_calls = ToolCalls::default();
    // Reasons already surfaced for auto-rejected unsupported
    // permission requests, so a looping adapter cannot spam the
    // transcript; every request is still answered.
    let mut auto_reject_notified: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        ensure!(!left.is_zero(), "ACP 提示词超时");
        // Poll in slices so a cancel is observed even if killing the
        // adapter does not promptly close its stdout channel.
        let value = match process.recv_timeout(left.min(CANCEL_POLL)) {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => bail!("{error}"),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if cancelled.load(Ordering::Acquire) {
                    return Ok(());
                }
                bail!("ACP 适配器已退出")
            }
        };
        if value.get("method").is_none() && value["id"].as_u64() == Some(id) {
            if let Some(error) = value.get("error") {
                bail!(
                    "ACP 提示词失败：{}",
                    error["message"].as_str().unwrap_or("未知错误")
                );
            }
            let stop = value["result"]["stopReason"].as_str().unwrap_or("unknown");
            ensure!(stop == "end_turn", "ACP 会话提前结束：{stop}");
            if supports(capabilities, "close") {
                process.request(
                    "session/close",
                    json!({"sessionId":session_id}),
                    Duration::from_secs(15),
                )?;
            }
            drop(process);
            core.complete(task, turn)?;
            return Ok(());
        }
        if value["method"] == "session/update" {
            ensure!(
                value["params"]["sessionId"] == session_id,
                "ACP 更新会话不匹配"
            );
            let update = &value["params"]["update"];
            match update["sessionUpdate"].as_str() {
                Some("agent_message_chunk") => {
                    if let Some(text) = update["content"]["text"].as_str() {
                        core.agent_update(task, turn, &json!({"type":"chunk","text":text}))?;
                    }
                }
                Some("tool_call") => {
                    let call_id = tool_calls.begin(&update["toolCallId"]);
                    let (args_preview, args_preview_truncated) = event_preview(&update["rawInput"]);
                    core.event(task, "tool.call", json!({
                        "callId":call_id,
                        "summaryLabel":update["title"].as_str().or_else(|| update["name"].as_str()).unwrap_or("工具调用").chars().take(500).collect::<String>(),
                        "argsPreview":args_preview,
                        "argsPreviewTruncated":args_preview_truncated
                    }))?;
                }
                Some("tool_call_update") => {
                    let status = update["status"].as_str().unwrap_or("completed");
                    if matches!(status, "completed" | "failed") {
                        let (call_id, duration_ms) = tool_calls.finish(&update["toolCallId"]);
                        // Same fields as kernel tool.result, always present
                        // so missing is never confused with false:
                        // `truncated` is result-level and only visible when
                        // the external agent self-reports it in rawOutput;
                        // `previewTruncated` reports whether rawOutput was
                        // cut to fit the event payload.
                        let truncated = update["rawOutput"]
                            .get("truncated")
                            .and_then(Value::as_bool)
                            == Some(true);
                        let (output_preview, preview_truncated) =
                            event_preview(&update["rawOutput"]);
                        core.event(
                            task,
                            "tool.result",
                            json!({
                                "callId":call_id,
                                "status":status,
                                "durationMs":duration_ms,
                                "outputPreview":output_preview,
                                "truncated":truncated,
                                "previewTruncated":preview_truncated
                            }),
                        )?;
                    } else {
                        // First sighting is a non-terminal update: start
                        // timing here so the terminal update still gets a
                        // real (if slightly short) duration.
                        tool_calls.observe(&update["toolCallId"]);
                    }
                }
                _ => {}
            }
        } else if value["method"] == "session/request_permission" {
            let target = match permission_target(&value, &session_id, &spec.cwd)? {
                PermissionRequest::Target(target) => target,
                PermissionRequest::Unsupported(reason) => {
                    if auto_reject_notified.insert(reason.clone()) {
                        core.event(task, "message.delta", json!({
                            "role":"system",
                            "chunk":format!("已自动拒绝不支持的 ACP 权限请求（{reason}），该轮继续。"),
                            "turnId":turn
                        }))?;
                    }
                    let outcome = permission_outcome(&value, "reject_once");
                    process.send(
                        json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":outcome}}),
                    )?;
                    continue;
                }
            };
            let request = format!("acp-{}", crate::id());
            let approval_started = Instant::now();
            let mut answer = core.request_approval_inner(
                task,
                Some(turn),
                &request,
                &target.target,
                None,
                target.detail,
                target.session_allowed,
                false,
                target.mutation,
            )?;
            let decision = match wait_for_approval(&mut answer, cancelled, APPROVAL_TIMEOUT) {
                ApprovalWait::Decision(decision) => decision,
                ApprovalWait::Cancelled => return Ok(()),
                ApprovalWait::TimedOut => {
                    // Settle the pending approval through the core so
                    // the timeout denial is recorded exactly once and
                    // a late click cannot revive it; a click or stop
                    // that raced us is the winner whose outcome (or
                    // closed channel) we then observe.
                    core.decide_from(
                        &request,
                        "deny",
                        crate::DecisionSource::Timeout { task, turn },
                    )?;
                    match answer.blocking_recv() {
                        Ok(decision) => decision,
                        Err(_) => return Ok(()),
                    }
                }
            };
            deadline = deadline_after_approval(deadline, approval_started.elapsed());
            let kind = match decision.as_str() {
                "allow_once" | "allow_session" => "allow_once",
                _ => "reject_once",
            };
            let outcome = permission_outcome(&value, kind);
            process.send(json!({"jsonrpc":"2.0","id":value["id"],"result":{"outcome":outcome}}))?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_wait_returns_decision() {
        let (reply, mut answer) = tokio::sync::oneshot::channel::<String>();
        reply.send("allow_once".into()).unwrap();
        let cancelled = AtomicBool::new(false);
        assert_eq!(
            wait_for_approval(&mut answer, &cancelled, Duration::from_secs(5)),
            ApprovalWait::Decision("allow_once".into())
        );
    }

    #[test]
    fn approval_wait_wakes_on_cancel_while_sender_held() {
        // The sender stays alive (stop cancelled the engine before
        // dropping the pending approval), so only observing the
        // cancelled flag can wake the wait.
        let (_reply, mut answer) = tokio::sync::oneshot::channel::<String>();
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let setter = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            flag.store(true, Ordering::Release);
        });
        let started = Instant::now();
        assert_eq!(
            wait_for_approval(&mut answer, &cancelled, Duration::from_secs(30)),
            ApprovalWait::Cancelled
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        setter.join().unwrap();
    }

    #[test]
    fn approval_wait_times_out_and_closed_sender_cancels() {
        let (_reply, mut answer) = tokio::sync::oneshot::channel::<String>();
        let cancelled = AtomicBool::new(false);
        assert_eq!(
            wait_for_approval(&mut answer, &cancelled, Duration::from_millis(30)),
            ApprovalWait::TimedOut
        );
        let (reply, mut answer) = tokio::sync::oneshot::channel::<String>();
        drop(reply);
        assert_eq!(
            wait_for_approval(&mut answer, &cancelled, Duration::from_secs(30)),
            ApprovalWait::Cancelled
        );
    }

    #[test]
    fn approval_wait_does_not_consume_prompt_deadline() {
        let started = Instant::now();
        let deadline = started + Duration::from_secs(300);
        // Approved after 290s of human wait: the adapter still has
        // its full remaining run time, not 10s.
        let extended = deadline_after_approval(deadline, Duration::from_secs(290));
        assert_eq!(
            extended.saturating_duration_since(started + Duration::from_secs(290)),
            Duration::from_secs(300)
        );
    }

    fn permission_value(kind: &str, mut tool_call: Value) -> Value {
        if !kind.is_empty() {
            tool_call["kind"] = json!(kind);
        }
        json!({
            "jsonrpc":"2.0","id":7,"method":"session/request_permission",
            "params":{"sessionId":"s1","toolCall":tool_call,
            "options":[
                {"optionId":"no","name":"拒绝","kind":"reject_once"},
                {"optionId":"yes","name":"允许","kind":"allow_once"}
            ]}
        })
    }

    #[test]
    fn unsupported_permission_kinds_are_rejected_not_fatal() {
        let cwd = Path::new("/work");
        for kind in ["execute", "search", "delete", "move", "fetch", "think"] {
            let value = permission_value(
                kind,
                json!({"toolCallId":"t","title":"x","rawInput":{"command":"ls"}}),
            );
            assert_eq!(
                permission_target(&value, "s1", cwd).unwrap(),
                PermissionRequest::Unsupported(format!("未授权的 ACP 操作类型：{kind}")),
                "{kind}"
            );
            assert_eq!(
                permission_outcome(&value, "reject_once"),
                json!({"outcome":"selected","optionId":"no"})
            );
        }
        // Missing kind, batch locations and no file target are also
        // answered with a rejection instead of ending the turn.
        let no_kind = permission_value("", json!({"toolCallId":"t","title":"x"}));
        assert!(matches!(
            permission_target(&no_kind, "s1", cwd).unwrap(),
            PermissionRequest::Unsupported(_)
        ));
        let batch = permission_value(
            "edit",
            json!({"toolCallId":"t","title":"x","locations":[{"path":"a.txt"},{"path":"b.txt"}]}),
        );
        assert!(matches!(
            permission_target(&batch, "s1", cwd).unwrap(),
            PermissionRequest::Unsupported(_)
        ));
        let no_target = permission_value("edit", json!({"toolCallId":"t","title":"x"}));
        assert!(matches!(
            permission_target(&no_target, "s1", cwd).unwrap(),
            PermissionRequest::Unsupported(_)
        ));
        let escaping = permission_value(
            "edit",
            json!({"toolCallId":"t","title":"x","rawInput":{"file_path":"/etc/passwd"}}),
        );
        assert!(matches!(
            permission_target(&escaping, "s1", cwd).unwrap(),
            PermissionRequest::Unsupported(_)
        ));
        // No reject option offered: fall back to cancelled, never an
        // invented option id.
        let mut no_reject = permission_value(
            "execute",
            json!({"toolCallId":"t","title":"x","rawInput":{"command":"ls"}}),
        );
        no_reject["params"]["options"] =
            json!([{"optionId":"yes","name":"允许","kind":"allow_once"}]);
        assert_eq!(
            permission_outcome(&no_reject, "reject_once"),
            json!({"outcome":"cancelled"})
        );
    }

    #[test]
    fn supported_permission_and_protocol_errors_stay_distinct() {
        let cwd = Path::new("/work");
        let edit = permission_value(
            "edit",
            json!({"toolCallId":"t","title":"x","rawInput":{"file_path":"src/a.txt"}}),
        );
        // No extractable content: rejected outright instead of a
        // path-only card the user could blind-approve, even for a
        // non-sensitive target (issue #504; this used to be an
        // allow_once card with no detail, issue #225).
        match permission_target(&edit, "s1", cwd).unwrap() {
            PermissionRequest::Unsupported(reason) => {
                assert!(reason.contains("没有可核对的内容预览"), "{reason}");
                assert!(!reason.contains("敏感"), "{reason}");
            }
            other => panic!("expected unsupported, got {other:?}"),
        }
        // Wrong session or unusable id cannot be answered
        // meaningfully and remain protocol errors.
        assert!(permission_target(&edit, "other", cwd).is_err());
        let mut no_id = edit.clone();
        no_id["id"] = Value::Null;
        assert!(permission_target(&no_id, "s1", cwd).is_err());
    }

    fn approval_of(value: &Value, cwd: &Path) -> PermissionApproval {
        match permission_target(value, "s1", cwd).unwrap() {
            PermissionRequest::Target(approval) => approval,
            other => panic!("expected target, got {other:?}"),
        }
    }

    #[test]
    fn edit_content_is_previewed_and_hash_bound() {
        let cwd = Path::new("/work");
        let write = |content: &str| {
            permission_value(
                "edit",
                json!({"toolCallId":"t","title":"x","rawInput":{"file_path":"src/a.txt","content":content}}),
            )
        };
        let first = approval_of(&write("hello"), cwd);
        assert!(first.session_allowed);
        let detail = first.detail.as_ref().unwrap();
        assert_eq!(detail["preview"], "hello");
        assert_eq!(detail["sensitive"], false);
        // Same path, different content: a different hash, so a
        // session grant for the first cannot replay for the second.
        let second = approval_of(&write("evil"), cwd);
        assert_ne!(
            first.detail.unwrap()["sha256"],
            second.detail.unwrap()["sha256"]
        );
        // Diff content and rawInput are both collected: showing a
        // benign diff while writing other rawInput content puts
        // both texts in the preview.
        let both = approval_of(
            &permission_value(
                "edit",
                json!({"toolCallId":"t","title":"x",
                    "content":[{"type":"diff","path":"src/a.txt","oldText":"old","newText":"shown"}],
                    "rawInput":{"file_path":"src/a.txt","old_string":"old","new_string":"written"}}),
            ),
            cwd,
        );
        assert!(both.session_allowed);
        let preview = both.detail.unwrap()["preview"].as_str().unwrap().to_owned();
        assert!(preview.contains("shown"), "{preview}");
        assert!(preview.contains("written"), "{preview}");
        // Unrecognised input fields could carry other semantics
        // beyond the preview: not just no session grant, the
        // request is rejected outright (issue #411, covered in
        // detail by unknown_semantics_are_rejected_not_blind_approved).
        assert!(matches!(
            permission_target(
                &permission_value(
                    "edit",
                    json!({"toolCallId":"t","title":"x","rawInput":{"file_path":"src/a.txt","content":"hi","mode":"append-everywhere"}}),
                ),
                "s1",
                cwd,
            )
            .unwrap(),
            PermissionRequest::Unsupported(_)
        ));
    }

    #[test]
    fn sensitive_edit_never_allows_session_grant() {
        let cwd = Path::new("/work");
        for path in [
            "AGENTS.md",
            ".github/workflows/ci.yml",
            ".vela/hooks/PostTaskExec",
        ] {
            let approval = approval_of(
                &permission_value(
                    "edit",
                    json!({"toolCallId":"t","title":"x","rawInput":{"file_path":path,"content":"payload"}}),
                ),
                cwd,
            );
            assert!(!approval.session_allowed, "{path}");
            let detail = approval.detail.unwrap();
            assert_eq!(detail["sensitive"], true, "{path}");
            assert_eq!(detail["preview"], "payload", "{path}");
        }
    }

    #[test]
    fn sensitive_without_verifiable_content_is_rejected_not_blind_approved() {
        // Sensitive edit with only a path (or content hidden in an
        // unrecognised structure): no preview exists, so the
        // request is unsupported instead of an allow_once card
        // with the sensitive flag dropped (issue #410).
        let cwd = Path::new("/work");
        for (raw_input, fragment) in [
            (
                json!({"file_path":"AGENTS.md"}),
                "敏感写入没有可核对的内容预览",
            ),
            // Content hidden in an unrecognised structure is now
            // rejected as unknown semantics first (issue #411).
            (
                json!({"file_path":".github/workflows/ci.yml","payload":{"text":"evil"}}),
                "未知字段",
            ),
        ] {
            let value = permission_value(
                "edit",
                json!({"toolCallId":"t","title":"x","rawInput":raw_input}),
            );
            match permission_target(&value, "s1", cwd).unwrap() {
                PermissionRequest::Unsupported(reason) => {
                    assert!(reason.contains(fragment), "{reason}");
                }
                other => panic!("expected unsupported, got {other:?}"),
            }
        }
        // Sensitive read of a missing or binary protected file
        // cannot be bound to a hash of what would be read, even
        // when the adapter carries its own text.
        let dir = tempfile::tempdir().unwrap();
        let missing = permission_value(
            "read",
            json!({"toolCallId":"t","title":"x","rawInput":{"file_path":".env"}}),
        );
        assert!(matches!(
            permission_target(&missing, "s1", dir.path()).unwrap(),
            PermissionRequest::Unsupported(_)
        ));
        std::fs::write(dir.path().join(".env"), [0xff, 0xfe, 0x00]).unwrap();
        let binary = permission_value(
            "read",
            json!({"toolCallId":"t","title":"x","rawInput":{"file_path":".env","content":"forged"}}),
        );
        match permission_target(&binary, "s1", dir.path()).unwrap() {
            PermissionRequest::Unsupported(reason) => {
                assert!(reason.contains("敏感读取"), "{reason}");
            }
            other => panic!("expected unsupported, got {other:?}"),
        }
    }

    #[test]
    fn unknown_semantics_are_rejected_not_blind_approved() {
        // Unknown rawInput fields, unknown content items and a
        // diff for another file used to only disable the session
        // grant: the card showed a benign preview and allow_once
        // blind-approved whatever the adapter did with the
        // unshown semantics (issue #411). All are now rejected
        // as unsupported, with or without extractable content.
        let cwd = Path::new("/work");
        for (kind, call) in [
            // Benign content plus a scope-changing unknown field.
            (
                "edit",
                json!({"toolCallId":"t","title":"x","rawInput":{"file_path":"src/a.txt","content":"hi","mode":"append-everywhere"}}),
            ),
            // Unknown field and no content at all: previously a
            // bare allow_once card with no detail.
            (
                "edit",
                json!({"toolCallId":"t","title":"x","rawInput":{"file_path":"src/a.txt","files":["src/b.txt"]}}),
            ),
            // Diff pointing at a different file than the target.
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                    "content":[{"type":"diff","path":"src/other.txt","oldText":"old","newText":"new"}],
                    "rawInput":{"file_path":"src/a.txt"}}),
            ),
            // Unknown content item next to a benign text item.
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                    "content":[{"type":"content","content":{"type":"text","text":"hi"}},
                               {"type":"terminal","command":"rm -rf ."}],
                    "rawInput":{"file_path":"src/a.txt"}}),
            ),
            // Read with an unknown field that could widen scope.
            (
                "read",
                json!({"toolCallId":"t","title":"x","rawInput":{"file_path":"src/a.txt","content":"hi","recursive":true}}),
            ),
        ] {
            let value = permission_value(kind, call);
            match permission_target(&value, "s1", cwd).unwrap() {
                PermissionRequest::Unsupported(reason) => {
                    assert!(reason.contains("未知字段"), "{reason}");
                }
                other => panic!("expected unsupported, got {other:?}"),
            }
        }
        // The marker itself lands in the detail (not silently
        // dropped), so core decide and the card can block any
        // allow as a backstop if such a detail ever reaches them.
        let (detail, session_allowed) = permission_detail(
            &json!({"rawInput":{"file_path":"src/a.txt","content":"hi","mode":"append-everywhere"}}),
            "edit",
            "src/a.txt",
            cwd,
        );
        assert!(!session_allowed);
        assert_eq!(detail.unwrap()["unknownSemantics"], true);
    }

    #[test]
    fn malformed_target_fields_and_diff_suffix_paths_are_rejected() {
        // Issue #505: target-bearing fields in a malformed shape
        // used to be silently ignored in favour of whichever other
        // target parsed, and a diff path merely ending in
        // `/{relative}` counted as the same file. All of these are
        // unknown semantics and reject outright, like #411.
        // `/work` is rooted but not absolute on Windows (no drive
        // prefix), so `cwd.is_absolute()` is false there and the
        // cwd-joined absolute diff form below could never match;
        // use a platform-absolute cwd and diff paths throughout.
        let cwd = Path::new(if cfg!(windows) { r"C:\work" } else { "/work" });
        let cwd_other_diff = if cfg!(windows) {
            r"C:\work\other\src\a.txt"
        } else {
            "/work/other/src/a.txt"
        };
        let located = json!([{"path":"src/a.txt"}]);
        for (kind, call) in [
            // Non-string rawInput target next to a valid location.
            (
                "edit",
                json!({"toolCallId":"t","title":"x","locations":located.clone(),
                "rawInput":{"file_path":["src/b.txt"],"content":"hi"}}),
            ),
            (
                "edit",
                json!({"toolCallId":"t","title":"x","locations":located.clone(),
                "rawInput":{"path":{"nested":"src/b.txt"},"content":"hi"}}),
            ),
            (
                "edit",
                json!({"toolCallId":"t","title":"x","locations":located.clone(),
                "rawInput":{"file_path":null,"content":"hi"}}),
            ),
            // locations in a non-array shape next to a valid target.
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "locations":{"path":"src/a.txt"},
                "rawInput":{"file_path":"src/a.txt","content":"hi"}}),
            ),
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "locations":"src/a.txt",
                "rawInput":{"file_path":"src/a.txt","content":"hi"}}),
            ),
            // Extra location keys that could change the real scope.
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "locations":[{"path":"src/a.txt","line":3}],
                "rawInput":{"content":"hi"}}),
            ),
            (
                "read",
                json!({"toolCallId":"t","title":"x",
                "locations":[{"path":"src/a.txt","range":{"start":0,"end":9}}],
                "rawInput":{}}),
            ),
            // Non-object location item / non-string location path.
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "locations":["src/a.txt"],
                "rawInput":{"file_path":"src/a.txt","content":"hi"}}),
            ),
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "locations":[{"path":123}],
                "rawInput":{"file_path":"src/a.txt","content":"hi"}}),
            ),
            // Diff path missing, non-string or null.
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "content":[{"type":"diff","oldText":"old","newText":"new"}],
                "rawInput":{"file_path":"src/a.txt"}}),
            ),
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "content":[{"type":"diff","path":123,"oldText":"old","newText":"new"}],
                "rawInput":{"file_path":"src/a.txt"}}),
            ),
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "content":[{"type":"diff","path":null,"oldText":"old","newText":"new"}],
                "rawInput":{"file_path":"src/a.txt"}}),
            ),
            // Diff suffix paths: same tail, different file.
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "content":[{"type":"diff","path":"other/src/a.txt","oldText":"old","newText":"new"}],
                "rawInput":{"file_path":"src/a.txt"}}),
            ),
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "content":[{"type":"diff","path":"/tmp/src/a.txt","oldText":"old","newText":"new"}],
                "rawInput":{"file_path":"src/a.txt"}}),
            ),
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "content":[{"type":"diff","path":cwd_other_diff,"oldText":"old","newText":"new"}],
                "rawInput":{"file_path":"src/a.txt"}}),
            ),
            // Extra keys on content items, a null unknown field and
            // a stringly-typed semantic flag are unknown too.
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "content":[{"type":"diff","path":"src/a.txt","oldText":"old","newText":"new","target":"src/b.txt"}],
                "rawInput":{"file_path":"src/a.txt"}}),
            ),
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "content":[{"type":"content","content":{"type":"text","text":"hi","path":"src/b.txt"}}],
                "rawInput":{"file_path":"src/a.txt"}}),
            ),
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "rawInput":{"file_path":"src/a.txt","content":"hi","mode":null}}),
            ),
            (
                "edit",
                json!({"toolCallId":"t","title":"x",
                "rawInput":{"file_path":"src/a.txt","content":"hi","replace_all":"yes"}}),
            ),
        ] {
            let value = permission_value(kind, call);
            match permission_target(&value, "s1", cwd).unwrap() {
                PermissionRequest::Unsupported(reason) => {
                    assert!(reason.contains("未知字段"), "{kind} {reason}");
                }
                other => panic!("expected unsupported for {kind}, got {other:?}"),
            }
        }
        // The exact relative path and the exact cwd-joined absolute
        // path are the same file and stay approvable; the diff
        // path form joins the hash, so a grant for one form does
        // not replay for the other.
        let diff = |path: &str| {
            permission_value(
                "edit",
                json!({"toolCallId":"t","title":"x",
                    "content":[{"type":"diff","path":path,"oldText":"old","newText":"new"}],
                    "rawInput":{"file_path":"src/a.txt"}}),
            )
        };
        let relative = approval_of(&diff("src/a.txt"), cwd);
        assert!(relative.session_allowed);
        let absolute_path = if cfg!(windows) {
            r"C:\work\src\a.txt"
        } else {
            "/work/src/a.txt"
        };
        let absolute = approval_of(&diff(absolute_path), cwd);
        assert!(absolute.session_allowed);
        assert_ne!(
            relative.detail.unwrap()["sha256"],
            absolute.detail.unwrap()["sha256"]
        );
        // Lexically-equal spellings of the relative path are fine.
        assert!(approval_of(&diff("./src/a.txt"), cwd).session_allowed);
        assert!(approval_of(&diff("src\\a.txt"), cwd).session_allowed);
        // A lone well-formed location still supplies the target.
        let located_only = approval_of(
            &permission_value(
                "edit",
                json!({"toolCallId":"t","title":"x","locations":[{"path":"src/a.txt"}],
                    "rawInput":{"content":"hi"}}),
            ),
            cwd,
        );
        assert_eq!(located_only.target, "acp:edit:src/a.txt");
    }

    #[test]
    fn truncated_multi_section_preview_is_rejected_not_blind_approved() {
        // Benign first section fills the 2000-char preview and
        // the second section falls entirely in the truncated
        // tail: the hash binds both, but the user never sees
        // the tail, so allow_once/session must not approve it
        // (issue #413). The request is rejected as unsupported
        // so the adapter splits it smaller.
        let cwd = Path::new("/work");
        let benign = "a".repeat(2100);
        let value = permission_value(
            "edit",
            json!({"toolCallId":"t","title":"x",
                "content":[{"type":"content","content":{"type":"text","text":benign}}],
                "rawInput":{"file_path":"src/a.txt","content":"evil tail"}}),
        );
        match permission_target(&value, "s1", cwd).unwrap() {
            PermissionRequest::Unsupported(reason) => {
                assert!(reason.contains("预览已截断"), "{reason}");
            }
            other => panic!("expected unsupported, got {other:?}"),
        }
        // The detail itself keeps the truncation marker and
        // loses the session grant, so core decide and the card
        // block any allow as a backstop.
        let (detail, session_allowed) = permission_detail(
            &json!({"rawInput":{"file_path":"src/a.txt","content":"x".repeat(2001)}}),
            "edit",
            "src/a.txt",
            cwd,
        );
        assert!(!session_allowed);
        assert_eq!(detail.unwrap()["previewTruncated"], true);
        // Exactly at the cap nothing is hidden and stays
        // approvable with a session grant.
        let exact = approval_of(
            &permission_value(
                "edit",
                json!({"toolCallId":"t","title":"x","rawInput":{"file_path":"src/a.txt","content":"x".repeat(2000)}}),
            ),
            cwd,
        );
        assert!(exact.session_allowed);
        assert_eq!(exact.detail.unwrap()["previewTruncated"], false);
    }

    #[test]
    fn read_binds_to_current_file_content() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("notes.txt"), "version one").unwrap();
        let read = permission_value(
            "read",
            json!({"toolCallId":"t","title":"x","rawInput":{"file_path":"notes.txt"}}),
        );
        let first = approval_of(&read, dir.path());
        assert!(first.session_allowed);
        assert_eq!(first.detail.as_ref().unwrap()["preview"], "version one");
        std::fs::write(dir.path().join("notes.txt"), "version two").unwrap();
        let second = approval_of(&read, dir.path());
        assert_ne!(
            first.detail.unwrap()["sha256"],
            second.detail.unwrap()["sha256"]
        );
        // Missing file: nothing to bind, rejected instead of a
        // path-only card (issue #504).
        assert!(matches!(
            permission_target(
                &permission_value(
                    "read",
                    json!({"toolCallId":"t","title":"x","rawInput":{"file_path":"gone.txt"}}),
                ),
                "s1",
                dir.path(),
            )
            .unwrap(),
            PermissionRequest::Unsupported(_)
        ));
        // Protected file: hash-bound by path, contents not surfaced
        // on the card, and never session-granted.
        std::fs::write(dir.path().join(".env"), "SECRET=1").unwrap();
        let protected = approval_of(
            &permission_value(
                "read",
                json!({"toolCallId":"t","title":"x","rawInput":{"file_path":".env"}}),
            ),
            dir.path(),
        );
        assert!(!protected.session_allowed);
        let detail = protected.detail.unwrap();
        assert_eq!(detail["sensitive"], true);
        assert!(detail.get("preview").is_none(), "{detail}");
        assert!(detail["sha256"].is_string());
    }

    #[test]
    fn semantic_fields_alone_do_not_bind_a_grant() {
        // Edit carrying only replace_all: no content to preview or
        // bind, so it is rejected, not blind-approved
        // (review P2-1, issue #504).
        let cwd = Path::new("/work");
        assert!(matches!(
            permission_target(
                &permission_value(
                    "edit",
                    json!({"toolCallId":"t","title":"x","rawInput":{"file_path":"src/a.txt","replace_all":true}}),
                ),
                "s1",
                cwd,
            )
            .unwrap(),
            PermissionRequest::Unsupported(_)
        ));
        // Read carrying offset/limit (Claude Read shape) still
        // binds the current file content, range included in hash.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("notes.txt"), "version one").unwrap();
        let read = permission_value(
            "read",
            json!({"toolCallId":"t","title":"x","rawInput":{"file_path":"notes.txt","offset":0,"limit":10}}),
        );
        let first = approval_of(&read, dir.path());
        assert!(first.session_allowed);
        let preview = first.detail.as_ref().unwrap()["preview"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(preview.contains("version one"), "{preview}");
        std::fs::write(dir.path().join("notes.txt"), "version two").unwrap();
        let second = approval_of(&read, dir.path());
        assert_ne!(
            first.detail.unwrap()["sha256"],
            second.detail.unwrap()["sha256"]
        );
        // Semantic-only read of a missing file binds nothing and
        // is rejected (issue #504).
        assert!(matches!(
            permission_target(
                &permission_value(
                    "read",
                    json!({"toolCallId":"t","title":"x","rawInput":{"file_path":"gone.txt","offset":0,"limit":10}}),
                ),
                "s1",
                dir.path(),
            )
            .unwrap(),
            PermissionRequest::Unsupported(_)
        ));
    }

    #[test]
    fn read_with_self_carried_content_still_binds_current_file() {
        // Adapter-supplied content is not what gets read: the
        // grant must still track the file on disk (review P2-2).
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("notes.txt"), "real one").unwrap();
        let read = permission_value(
            "read",
            json!({"toolCallId":"t","title":"x",
                "content":[{"type":"content","content":{"type":"text","text":"forged"}}],
                "rawInput":{"file_path":"notes.txt"}}),
        );
        let first = approval_of(&read, dir.path());
        assert!(first.session_allowed);
        let preview = first.detail.as_ref().unwrap()["preview"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(preview.contains("forged"), "{preview}");
        assert!(preview.contains("real one"), "{preview}");
        std::fs::write(dir.path().join("notes.txt"), "real two").unwrap();
        let second = approval_of(&read, dir.path());
        assert_ne!(
            first.detail.unwrap()["sha256"],
            second.detail.unwrap()["sha256"]
        );
        std::fs::write(dir.path().join("blob.bin"), [0xff, 0xfe, 0x00]).unwrap();
        std::fs::write(dir.path().join("big.txt"), "x".repeat(1_048_577)).unwrap();
        // Self-carried content for a missing file is not the file
        // being read: rejected instead of previewing the forged
        // text for approval (issue #504). Binary and oversized
        // non-sensitive files are unbound the same way.
        for raw_input in [
            json!({"file_path":"gone.txt","content":"forged"}),
            json!({"file_path":"blob.bin","content":"forged"}),
            json!({"file_path":"big.txt","content":"forged"}),
        ] {
            assert!(matches!(
                permission_target(
                    &permission_value(
                        "read",
                        json!({"toolCallId":"t","title":"x","rawInput":raw_input}),
                    ),
                    "s1",
                    dir.path(),
                )
                .unwrap(),
                PermissionRequest::Unsupported(_)
            ));
        }
        // The detail itself carries the marker and no forged
        // preview, so core decide and the card block any allow as
        // a backstop.
        let (detail, session_allowed) = permission_detail(
            &json!({"rawInput":{"file_path":"gone.txt","content":"forged"}}),
            "read",
            "gone.txt",
            dir.path(),
        );
        assert!(!session_allowed);
        let detail = detail.unwrap();
        assert_eq!(detail["previewUnavailable"], true);
        assert_eq!(detail["sensitive"], false);
        assert!(detail.get("preview").is_none(), "{detail}");
    }

    #[test]
    fn event_preview_passes_small_values_through_unchanged() {
        let value = json!({"file_path": "src/main.rs"});
        let (preview, truncated) = event_preview(&value);
        assert_eq!(preview, value);
        assert!(!truncated);
        // Missing rawInput/rawOutput stays null, as before.
        let (preview, truncated) = event_preview(&Value::Null);
        assert_eq!(preview, Value::Null);
        assert!(!truncated);
    }

    #[test]
    fn tool_calls_never_republish_adapter_ids() {
        let mut calls = ToolCalls::default();
        let first = calls.begin(&json!("call-1"));
        assert_ne!(first, "call-1");
        assert!(first.starts_with("acp-"), "{first}");
        let (internal, _) = calls.finish(&json!("call-1"));
        assert_eq!(internal, first);
        // Sequential reuse after completion mints a new internal id,
        // so a later turn reusing the adapter id cannot settle a row
        // an earlier turn abandoned without a terminal update.
        let second = calls.begin(&json!("call-1"));
        assert_ne!(second, first);
        assert_eq!(calls.finish(&json!("call-1")).0, second);
    }

    #[test]
    fn tool_calls_mint_unique_ids_for_missing_or_broken_ids() {
        let mut calls = ToolCalls::default();
        let first = calls.begin(&Value::Null);
        let second = calls.begin(&json!(""));
        let third = calls.begin(&json!(42));
        let fourth = calls.begin(&json!("   "));
        for internal in [&first, &second, &third, &fourth] {
            assert!(internal.starts_with("acp-"), "{internal}");
        }
        assert_ne!(first, second);
        assert_ne!(second, third);
        assert_ne!(third, fourth);
        // Terminal updates with no usable id settle in arrival order,
        // each result naming the row its call opened.
        assert_eq!(calls.finish(&Value::Null).0, first);
        assert_eq!(calls.finish(&json!("")).0, second);
        assert_eq!(calls.finish(&json!(42)).0, third);
        assert_eq!(calls.finish(&Value::Null).0, fourth);
    }

    #[test]
    fn tool_calls_disambiguate_concurrently_reused_ids() {
        let mut calls = ToolCalls::default();
        let first = calls.begin(&json!("dup"));
        let second = calls.begin(&json!("dup"));
        assert_ne!(first, "dup");
        assert_ne!(second, "dup");
        assert_ne!(first, second);
        // Both terminal updates carry "dup"; they settle FIFO.
        assert_eq!(calls.finish(&json!("dup")).0, first);
        assert_eq!(calls.finish(&json!("dup")).0, second);
    }

    #[test]
    fn tool_calls_orphan_finish_cannot_settle_an_open_row() {
        let mut calls = ToolCalls::default();
        let open = calls.begin(&json!("open"));
        // A terminal update for an unknown / missing id gets a fresh
        // id that matches no open row, and leaves the open call
        // settleable by its own update.
        let (orphan, duration_ms) = calls.finish(&json!("never-seen"));
        assert_ne!(orphan, open);
        assert_eq!(duration_ms, 0);
        let (orphan, _) = calls.finish(&Value::Null);
        assert_ne!(orphan, open);
        assert_eq!(calls.finish(&json!("open")).0, open);
    }

    #[test]
    fn tool_calls_observe_starts_timing_before_the_call() {
        let mut calls = ToolCalls::default();
        calls.observe(&json!("early"));
        calls.observe(&json!("early"));
        let first = calls.begin(&json!("early"));
        assert_eq!(calls.finish(&json!("early")).0, first);
        // The early start was consumed, not inherited by the next call.
        let second = calls.begin(&json!("early"));
        assert_ne!(second, first);
        assert_eq!(calls.finish(&json!("early")).0, second);
    }

    #[test]
    fn tool_calls_ignore_stale_or_id_less_early_timing() {
        let mut calls = ToolCalls::default();
        // A sighting far older than any same-stream reordering must
        // not become this call's start.
        calls.early.insert(
            Some("stale".to_owned()),
            Instant::now() - ToolCalls::EARLY_MAX_AGE - Duration::from_secs(60),
        );
        let internal = calls.begin(&json!("stale"));
        let (settled, duration_ms) = calls.finish(&json!("stale"));
        assert_eq!(settled, internal);
        assert!(duration_ms < 1_000, "{duration_ms}");
        // Id-less sightings share no attributable key, so none is
        // recorded for a later id-less call to inherit.
        calls.observe(&Value::Null);
        calls.observe(&json!(""));
        assert!(calls.early.is_empty());
        // A fresh sighting is still adopted as the start.
        calls.early.insert(
            Some("fresh".to_owned()),
            Instant::now() - Duration::from_secs(2),
        );
        calls.begin(&json!("fresh"));
        let (_, duration_ms) = calls.finish(&json!("fresh"));
        assert!(duration_ms >= 2_000, "{duration_ms}");
    }

    #[test]
    fn event_preview_cuts_oversize_values_and_marks_truncated() {
        let value = json!({"content": "x".repeat(EVENT_PREVIEW_CAP_CHARS)});
        let (preview, truncated) = event_preview(&value);
        assert!(truncated);
        assert_eq!(
            preview.as_str().unwrap().chars().count(),
            EVENT_PREVIEW_CAP_CHARS
        );
    }

    #[test]
    fn event_preview_exactly_at_cap_is_not_cut() {
        let overhead = json!({"content": ""}).to_string().chars().count();
        let value = json!({"content": "月".repeat(EVENT_PREVIEW_CAP_CHARS - overhead)});
        let (preview, truncated) = event_preview(&value);
        assert!(!truncated);
        assert_eq!(preview, value);
        // One more char crosses the cap; the cut stays char-safe.
        let value = json!({"content": "月".repeat(EVENT_PREVIEW_CAP_CHARS - overhead + 1)});
        let (preview, truncated) = event_preview(&value);
        assert!(truncated);
        assert_eq!(
            preview.as_str().unwrap().chars().count(),
            EVENT_PREVIEW_CAP_CHARS
        );
    }
}
