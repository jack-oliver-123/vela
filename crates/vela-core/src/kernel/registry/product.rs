use super::{Binding, ToolEntry};
use crate::bridge::BatchAction;
use crate::kernel::{commands, observability, Turn};
use anyhow::{bail, ensure, Context, Result};
use rusqlite::OptionalExtension;
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use std::time::Duration;

const MAX_RESULT_CHARS: usize = 32_000;

fn task_prop(description: &str) -> Value {
    json!({"type":"string","minLength":1,"description":description})
}

fn action_variant(action: &str, properties: Value, required: &[&str]) -> Value {
    let mut props = json!({"action":{"const":action}});
    for (key, value) in properties.as_object().into_iter().flatten() {
        props[key] = value.clone();
    }
    let mut req = vec!["action"];
    req.extend(required.iter().copied());
    json!({"type":"object","properties":props,"required":req,"additionalProperties":false})
}

fn schema_types(value: &Value) -> Vec<String> {
    match value["type"].as_str() {
        Some(kind) => vec![kind.to_owned()],
        None => value["type"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
    }
}

fn domain_schema(variants: Vec<Value>) -> Value {
    let mut action_enum = Vec::new();
    let mut properties = serde_json::Map::new();
    for variant in &variants {
        action_enum.push(variant["properties"]["action"]["const"].clone());
        for (key, value) in variant["properties"].as_object().into_iter().flatten() {
            if key == "action" {
                continue;
            }
            match properties.get_mut(key) {
                None => {
                    properties.insert(key.clone(), value.clone());
                }
                Some(existing) => {
                    // 同一参数在不同动作中可能有更宽松的类型（如 nullable），
                    // 合并 type 避免首胜覆盖导致模型无法按 schema 传值。
                    let mut merged = schema_types(existing);
                    for kind in schema_types(value) {
                        if !merged.contains(&kind) {
                            merged.push(kind);
                        }
                    }
                    if !merged.is_empty() {
                        existing["type"] = if merged.len() == 1 {
                            json!(merged[0])
                        } else {
                            json!(merged)
                        };
                    }
                }
            }
        }
    }
    properties.insert("action".into(), json!({"type":"string","enum":action_enum}));
    json!({
        "type":"object",
        "properties":properties,
        "required":["action"],
        "additionalProperties":false,
    })
}

fn variants_for(tool: &str) -> Vec<Value> {
    match tool {
        "vela_task_control" => task_control_variants(),
        "vela_workspace_ops" => workspace_ops_variants(),
        "vela_catalog" => catalog_variants(),
        "vela_policy_ops" => policy_ops_variants(),
        "vela_memory_skills" => memory_skills_variants(),
        "vela_terminal_ops" => terminal_ops_variants(),
        "vela_ops_status" => ops_status_variants(),
        _ => Vec::new(),
    }
}

pub(in crate::kernel) fn validate_variant(name: &str, action: &str, args: &Value) -> Result<()> {
    let variant = variants_for(name)
        .into_iter()
        .find(|variant| variant["properties"]["action"]["const"] == action)
        .with_context(|| format!("未知或未支持的 {name} 动作：{action}"))?;
    let properties = variant["properties"]
        .as_object()
        .context("产品工具 schema 缺少 properties")?;
    for key in args
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, _)| k.as_str())
    {
        ensure!(
            properties.contains_key(key),
            "动作 {action} 不支持参数 {key}"
        );
    }
    for required in variant["required"].as_array().into_iter().flatten() {
        let Some(key) = required.as_str() else {
            continue;
        };
        let Some(value) = args.get(key) else {
            bail!("缺少必填参数：{key}");
        };
        if value.is_null() {
            ensure!(
                schema_types(&properties[key])
                    .iter()
                    .any(|kind| kind == "null"),
                "参数 {key} 不能为 null"
            );
        }
    }
    Ok(())
}

fn parse<T: DeserializeOwned>(args: &Value) -> Result<T> {
    serde_json::from_value(args.clone()).map_err(|error| anyhow::anyhow!("工具参数无效：{error}"))
}

fn non_empty(value: &str, label: &str) -> Result<()> {
    ensure!(!value.trim().is_empty(), "{label}不能为空");
    Ok(())
}

fn foreign_task<'a>(turn: &Turn<'_>, task: &'a str) -> Result<&'a str> {
    non_empty(task, "任务 ID")?;
    turn.core.task(task)?;
    Ok(task)
}

fn other_task<'a>(turn: &Turn<'_>, task: &'a str, action: &str) -> Result<&'a str> {
    foreign_task(turn, task)?;
    ensure!(
        task != turn.task,
        "操作 {action} 不能作用于当前正在执行的任务，请在界面操作该任务或选择其他任务"
    );
    Ok(task)
}

fn approve_read(
    turn: &Turn<'_>,
    call: &str,
    target: &str,
    timeout: Duration,
    kind: &str,
    summary: Value,
) -> Result<()> {
    turn.approve_detailed(
        call,
        target,
        timeout,
        Some(meta_detail(kind, summary)),
        true,
        false,
        false,
    )
}

fn read_task<'a>(
    turn: &Turn<'_>,
    task: &'a str,
    action: &str,
    call: &str,
    timeout: Duration,
) -> Result<&'a str> {
    read_task_bound(turn, task, action, call, timeout, json!({}))
}

/// 跨任务读取审批：决定披露对象的参数（evidence 的 run/step/name、
/// memory 的 project、preview_skill_install 的 name/target 等）必须
/// 并入 summary（issue #468）。summary 经 meta_detail 进入审批预览供
/// 用户核对，其 sha256 同时绑定会话授权键，同 task 同 action 换参数
/// 不再复用「会话允许」；预览落库时被剔除（approvals::strip_preview_fields），
/// 事件库只留哈希，参数原文不落库。无额外参数的动作走 read_task。
fn read_task_bound<'a>(
    turn: &Turn<'_>,
    task: &'a str,
    action: &str,
    call: &str,
    timeout: Duration,
    params: Value,
) -> Result<&'a str> {
    foreign_task(turn, task)?;
    if task != turn.task {
        let mut summary = json!({"task":task});
        if let (Some(summary), Some(params)) = (summary.as_object_mut(), params.as_object()) {
            for (key, value) in params {
                summary.insert(key.clone(), value.clone());
            }
        }
        approve_read(
            turn,
            call,
            &format!("kernel:{action}:task:{task}"),
            timeout,
            action,
            summary,
        )?;
    }
    Ok(task)
}

fn content_detail(kind: &str, content: &str) -> Value {
    crate::content_approval_detail(kind, content, true)
}

fn meta_detail(kind: &str, summary: Value) -> Value {
    let text = format!("{} {}", kind, summary);
    crate::content_approval_detail(kind, &text, true)
}

fn trust_detail(turn: &Turn<'_>, repo: &str, hash: &str, previous_hash: &str) -> Result<Value> {
    let root = turn
        .core
        .repositories()?
        .into_iter()
        .find(|entry| entry.id == repo)
        .map(|entry| entry.root)
        .with_context(|| format!("仓库不存在：{repo}"))?;
    let mut sections = Vec::new();
    for (label, relative, limit) in [
        (".vela.yaml", ".vela.yaml", 256 * 1024),
        (".vela.local.yaml", ".vela.local.yaml", 256 * 1024),
        ("PreTaskExec", ".vela/hooks/PreTaskExec", 8192),
        ("PostTaskExec", ".vela/hooks/PostTaskExec", 8192),
    ] {
        let path = root.join(relative);
        if !path.try_exists()? {
            continue;
        }
        let bytes = crate::kernel::read_regular_bytes(
            &root,
            &path,
            limit,
            &format!("{label} 超出大小上限"),
        )?;
        let text = String::from_utf8(bytes).with_context(|| format!("{label} 不是 UTF-8 文本"))?;
        sections.push(format!("[{label}]\n{text}"));
    }
    let mut detail = content_detail("trust_repository", &sections.join("\n"));
    detail["repo"] = json!(repo);
    detail["hash"] = json!(hash);
    detail["previousTrustedHash"] = json!(previous_hash);
    detail["effect"] =
        json!("解冻该仓库 .vela.yaml / .vela.local.yaml / .vela/hooks 钩子与第三方技能");
    Ok(detail)
}

pub(in crate::kernel) fn engine_probe_value(engine: crate::Engine) -> Value {
    json!({
        "id":engine.id,
        "name":engine.name,
        "status":engine.status,
        "protocol":engine.protocol,
        "reason":engine.reason,
        "truncated":false,
    })
}

pub(in crate::kernel) fn mcp_probe_value(server: crate::McpServer) -> Value {
    json!({
        "id":server.id,
        "name":server.name,
        "status":server.status,
        "protocol":server.protocol,
        "reason":server.reason,
        "truncated":false,
    })
}

fn commit_detail(message: &str, diff: &str) -> Value {
    let files: Vec<&str> = diff
        .lines()
        .filter_map(|line| line.strip_prefix("diff --git a/"))
        .filter_map(|line| line.split_once(" b/").map(|(_, path)| path))
        .collect();
    let content = format!(
        "提交说明：{message}\n变更文件（{}）：{}\n差异：\n{diff}",
        files.len(),
        files.join(", ")
    );
    let mut detail = content_detail("commit", &content);
    detail["filesChanged"] = json!(files.len());
    detail["diffBytes"] = json!(diff.len());
    detail
}

fn command_preview(
    command: Option<&std::path::Path>,
    args: &[String],
    env_keys: &[String],
) -> String {
    format!(
        "命令：{}\n参数：{}\n环境变量键（值不回显）：{}",
        command
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "<内置>".into()),
        json!(args),
        env_keys.join(", ")
    )
}

fn engine_probe_detail(turn: &Turn<'_>, id: &str) -> Result<Value> {
    let engine = turn
        .core
        .engines()?
        .into_iter()
        .find(|engine| engine.id == id)
        .with_context(|| format!("引擎不存在：{id}"))?;
    let env_keys: Vec<String> = engine.env.keys().cloned().collect();
    let text = format!(
        "引擎 {id}（{}）将执行命令：\n{}",
        engine.name,
        command_preview(engine.command.as_deref(), &engine.args, &env_keys)
    );
    let mut detail = content_detail("probe_engine", &text);
    detail["id"] = json!(id);
    Ok(detail)
}

fn mcp_probe_detail(turn: &Turn<'_>, id: &str) -> Result<Value> {
    let server = turn
        .core
        .mcp_servers()?
        .into_iter()
        .find(|server| server.id == id)
        .with_context(|| format!("MCP 服务器不存在：{id}"))?;
    let text = format!(
        "MCP 服务器 {id}（{}）将执行命令：\n{}",
        server.name,
        command_preview(Some(&server.command), &server.args, &[])
    );
    let mut detail = content_detail("probe_mcp", &text);
    detail["id"] = json!(id);
    Ok(detail)
}

fn mcp_template_detail(turn: &Turn<'_>, preset: &str) -> Result<Value> {
    let template = turn
        .core
        .mcp_templates()
        .into_iter()
        .find(|template| template.preset == preset)
        .with_context(|| format!("MCP 模板不存在：{preset}"))?;
    let text = format!(
        "MCP 模板 {preset}（{}）将注册命令：\n{}\n说明：{}",
        template.name,
        command_preview(template.command.as_deref(), &template.args, &[]),
        template.note
    );
    let mut detail = content_detail("add_mcp_template", &text);
    detail["preset"] = json!(preset);
    Ok(detail)
}

/// Expanded commands one verification run will execute for `task` at
/// `tier`: configured steps with Pre/PostTaskExec hooks spliced in (the
/// same expansion execution uses), each with its cwd and the environment
/// variable names applied to it. Values are never shown. Approval cards
/// built from anything narrower would let hooks, cwd, and env ride along
/// unseen (issue #466).
fn verify_steps_detail(turn: &Turn<'_>, task: &str, tier: &str) -> Result<Vec<Value>> {
    let task_info = turn.core.task(task)?;
    let config = turn.core.trusted_config(&task_info.repo)?;
    let mut env_keys: Vec<String> = config.environment(&task_info).into_keys().collect();
    for key in ["VELA_ARTIFACTS_DIR", "VELA_VERIFY_STATUS"] {
        if !env_keys.iter().any(|existing| existing == key) {
            env_keys.push(key.to_owned());
        }
    }
    env_keys.sort();
    Ok(crate::jobs::expanded_verify_steps(&config, tier)
        .unwrap_or_default()
        .iter()
        .map(|expanded| {
            let step = &expanded.step;
            json!({
                "name": step.name,
                "run": step.run,
                "hook": expanded.hook,
                "cwd": step.cwd.as_deref().unwrap_or("."),
                "envKeys": env_keys,
                "when": step.when,
                "optional": step.optional,
                "timeoutSec": step.timeout_sec.unwrap_or(120),
            })
        })
        .collect())
}

fn batch_start_detail(
    turn: &Turn<'_>,
    nodes: &[crate::task_graph::TaskGraphNode],
    parallel: usize,
) -> Result<Value> {
    let mut sections = Vec::new();
    for node in nodes {
        let commands = verify_steps_detail(turn, &node.id, "fast")?;
        sections.push(format!("任务 {} 验收命令：{}", node.id, json!(commands)));
    }
    let mut detail = content_detail(
        "batch_start",
        &format!("并发 {parallel}\n{}", sections.join("\n")),
    );
    detail["nodes"] = json!(nodes.iter().map(|node| &node.id).collect::<Vec<_>>());
    detail["parallel"] = json!(parallel);
    Ok(detail)
}

fn batch_retry_detail(turn: &Turn<'_>, run: &str, revision: u64, node: &str) -> Result<Value> {
    // Retry re-dispatches more than the named node: every pending node
    // reachable after it succeeds runs too, so the card lists all of
    // them with their expanded commands (issue #466).
    let nodes = turn
        .core
        .verification_batch_retry_nodes(run, revision, node)?;
    let mut sections = Vec::new();
    for dispatchable in &nodes {
        other_task(turn, dispatchable, "batch_action(retry)")?;
        let commands = verify_steps_detail(turn, dispatchable, "fast")?;
        sections.push(format!("任务 {dispatchable} 验收命令：{}", json!(commands)));
    }
    let mut detail = content_detail(
        "batch_retry",
        &format!(
            "批次 {run} 修订 {revision} 重跑任务 {node}（成功后以下任务将继续验收）\n{}",
            sections.join("\n")
        ),
    );
    detail["run"] = json!(run);
    detail["revision"] = json!(revision);
    detail["node"] = json!(node);
    detail["nodes"] = json!(nodes);
    Ok(detail)
}

fn checkpoint_restore_detail(turn: &Turn<'_>, task: &str) -> Result<Value> {
    let db = turn.core.db()?;
    let (reference, created_at) = db
        .query_row(
            "SELECT git_ref,created_at FROM checkpoints WHERE task_id=? ORDER BY turn_index DESC LIMIT 1",
            [task],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()?
        .with_context(|| format!("任务 {task} 没有检查点"))?;
    drop(db);
    let path = turn.core.task(task)?.path;
    let diff = crate::workspace::git(&path, &["diff", "--name-only", "-z", &reference])
        .with_context(|| format!("无法计算任务 {task} 相对检查点 {reference} 的差异文件"))?;
    let untracked =
        crate::workspace::git(&path, &["ls-files", "--others", "--exclude-standard", "-z"])
            .with_context(|| format!("无法列出任务 {task} 的未跟踪文件"))?;
    let mut files: Vec<&str> = Vec::new();
    for file in diff
        .split_terminator('\0')
        .chain(untracked.split_terminator('\0'))
    {
        let file = file.trim();
        if !file.is_empty() && !files.contains(&file) {
            files.push(file);
        }
    }
    let text = format!(
        "回滚任务 {task} 到检查点 {reference}（创建于 {created_at}）\nrestore 前会先创建新的安全检查点；以下相对检查点有差异的文件将被回滚覆盖或删除（{}）：{}",
        files.len(),
        files.join(", ")
    );
    let mut detail = content_detail("checkpoint_restore", &text);
    detail["ref"] = json!(reference);
    detail["createdAt"] = json!(created_at);
    detail["filesOverwritten"] = json!(files);
    Ok(detail)
}

fn trust_skill_detail(turn: &Turn<'_>, task: &str, name: &str, digest: Option<&str>) -> Value {
    let effect = if digest.is_some() {
        "信任该技能并放行其文件清单".to_owned()
    } else {
        "撤销该技能的信任授权".to_owned()
    };
    let mut sections = vec![format!(
        "任务：{task}\n技能：{name}\n操作：{effect}\n目标摘要 \"digest\":{}",
        json!(digest)
    )];
    let preview = match turn.core.preview_skill(name) {
        Ok(preview) => {
            sections.push(format!(
                "版本：{}\n来源：{}\n摘要：{}\n文件（{}）：{}",
                preview.version,
                preview.source,
                preview.digest,
                preview.files.len(),
                preview.files.join(", ")
            ));
            Some(preview)
        }
        Err(error) => {
            // 预览失败不阻断撤销信任，但必须把原因写进审批详情，不能静默。
            sections.push(format!("预览失败：{error:#}"));
            None
        }
    };
    let mut detail = content_detail("trust_skill", &sections.join("\n"));
    detail["task"] = json!(task);
    detail["name"] = json!(name);
    detail["digest"] = json!(digest);
    if let Some(preview) = preview {
        detail["previewDigest"] = json!(preview.digest);
        detail["version"] = json!(preview.version);
        detail["source"] = json!(preview.source);
        detail["files"] = json!(preview.files);
        detail["totalBytes"] = json!(preview.total_bytes);
    }
    detail
}

fn receipt(action: &str, target: &str, extra: Value) -> Value {
    let mut out = json!({"ok":true,"action":action,"target":target});
    if let Some(object) = extra.as_object() {
        for (key, value) in object {
            out[key] = value.clone();
        }
    }
    out
}

fn cap_value(value: Value) -> Value {
    let serialized = value.to_string();
    if serialized.chars().count() <= MAX_RESULT_CHARS {
        return match value {
            Value::Object(_) => {
                let mut map = value.as_object().cloned().unwrap_or_default();
                map.insert("truncated".into(), json!(false));
                Value::Object(map)
            }
            _ => json!({"value":value,"truncated":false}),
        };
    }
    json!({
        "text":serialized.chars().take(MAX_RESULT_CHARS).collect::<String>(),
        "truncated":true,
    })
}

fn cap_string(text: String) -> Value {
    let truncated = text.chars().count() > MAX_RESULT_CHARS;
    let text: String = text.chars().take(MAX_RESULT_CHARS).collect();
    json!({"text":text,"truncated":truncated})
}

fn run_product(
    turn: &Turn<'_>,
    args: &Value,
    name: &str,
    call: &str,
    timeout: Duration,
) -> Result<Value> {
    ensure!(args.is_object(), "工具参数必须为 JSON 对象");
    let action = args["action"]
        .as_str()
        .context("缺少 action 或 action 不是字符串")?;
    validate_variant(name, action, args)?;
    match name {
        "vela_task_control" => task_control(turn, action, args, call, timeout),
        "vela_workspace_ops" => workspace_ops(turn, action, args, call, timeout),
        "vela_catalog" => catalog(turn, action, args, call, timeout),
        "vela_policy_ops" => policy_ops(turn, action, args, call, timeout),
        "vela_memory_skills" => memory_skills(turn, action, args, call, timeout),
        "vela_terminal_ops" => terminal_ops(turn, action, args, call, timeout),
        "vela_ops_status" => ops_status(turn, action, args, call, timeout),
        _ => bail!("未知产品工具：{name}"),
    }
}

fn task_control(
    turn: &Turn<'_>,
    action: &str,
    args: &Value,
    call: &str,
    timeout: Duration,
) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(tag = "action", rename_all = "snake_case")]
    enum Input {
        Prompt { task: String, text: String },
        Steer { task: String, text: String },
        Queue { task: String, text: String },
        Stop { task: String },
        Sleep { task: String },
        Wake { task: String },
        Archive { task: String },
        Cancel { task: String },
    }
    let input: Input = parse(args)?;
    let (task, text) = match &input {
        Input::Prompt { task, text }
        | Input::Steer { task, text }
        | Input::Queue { task, text } => (task.as_str(), Some(text.as_str())),
        Input::Stop { task }
        | Input::Sleep { task }
        | Input::Wake { task }
        | Input::Archive { task }
        | Input::Cancel { task } => (task.as_str(), None),
    };
    other_task(turn, task, action)?;
    if let Some(text) = text {
        non_empty(text, "消息")?;
        if matches!(
            input,
            Input::Prompt { .. } | Input::Steer { .. } | Input::Queue { .. }
        ) {
            ensure!(
                commands::skill_invocation(text)?.is_none(),
                "技能请由用户在对话中显式调用"
            );
        }
    }
    let title = turn.core.task(task)?.title;
    let target = format!("kernel:vela_task_control.{action}:{task}");
    let detail = match text {
        Some(text) => {
            let mut detail = content_detail(action, text);
            detail["title"] = json!(title);
            detail
        }
        None => meta_detail(action, json!({"task":task,"title":title})),
    };
    turn.approve_force(call, &target, timeout, detail)?;
    ensure!(
        turn.core.active_turn(turn.task).as_deref() == Some(turn.turn),
        "工具轮次已结束"
    );
    match &input {
        Input::Prompt { task, text } => turn.core.prompt(task, text)?,
        Input::Steer { task, text } => turn.core.steer(task, text)?,
        Input::Queue { task, text } => turn.core.queue(task, text)?,
        Input::Stop { task } => turn.core.stop(task)?,
        Input::Sleep { task } => turn.core.sleep(task)?,
        Input::Wake { task } => turn.core.wake(task)?,
        Input::Archive { task } => turn.core.archive(task)?,
        Input::Cancel { task } => turn.core.cancel(task)?,
    }
    Ok(receipt(action, task, json!({})))
}

fn workspace_ops(
    turn: &Turn<'_>,
    action: &str,
    args: &Value,
    call: &str,
    timeout: Duration,
) -> Result<Value> {
    match action {
        "evidence_index" => {
            #[derive(Deserialize)]
            struct Input {
                task: String,
                run: String,
                step: u64,
            }
            let input: Input = parse(args)?;
            let task = read_task_bound(
                turn,
                &input.task,
                "vela_workspace_ops.evidence_index",
                call,
                timeout,
                json!({"run":input.run,"step":input.step}),
            )?;
            return Ok(json!({
                "entries":turn.core.evidence_index(task, &input.run, input.step)?,
                "truncated":false
            }));
        }
        "evidence" => {
            #[derive(Deserialize)]
            struct Input {
                task: String,
                run: String,
                step: u64,
                name: String,
            }
            let input: Input = parse(args)?;
            let task = read_task_bound(
                turn,
                &input.task,
                "vela_workspace_ops.evidence",
                call,
                timeout,
                json!({"run":input.run,"step":input.step,"name":input.name}),
            )?;
            let data = turn
                .core
                .evidence(task, &input.run, input.step, &input.name)?;
            ensure!(
                data.len() <= MAX_RESULT_CHARS,
                "证据超过 {} 字节，请在 Vela 界面或数据目录查看",
                MAX_RESULT_CHARS
            );
            let bytes = data.len();
            return Ok(json!({"encoding":"base64","data":data,"bytes":bytes,"truncated":false}));
        }
        "integration_preflight" => {
            #[derive(Deserialize)]
            struct Input {
                task: String,
            }
            let input: Input = parse(args)?;
            let task = read_task(
                turn,
                &input.task,
                "vela_workspace_ops.integration_preflight",
                call,
                timeout,
            )?;
            let value = serde_json::to_value(turn.core.integration_preflight(task)?)?;
            return Ok(cap_value(value));
        }
        "batch_action" => {
            return workspace_batch(turn, args, call, timeout);
        }
        _ => {}
    }

    match action {
        "preview_commit" => {
            #[derive(Deserialize)]
            struct Input {
                task: String,
            }
            let input: Input = parse(args)?;
            other_task(turn, &input.task, "preview_commit")?;
            ensure!(
                !turn.core.active()?.contains_key(&input.task),
                "目标任务正在运行，请先停止后再预览提交"
            );
            let target = format!("kernel:vela_workspace_ops.preview_commit:{}", input.task);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail("preview_commit", json!({"task":input.task})),
            )?;
            Ok(cap_value(serde_json::to_value(
                turn.core.preview_commit(&input.task)?,
            )?))
        }
        "commit" => {
            #[derive(Deserialize)]
            struct Input {
                task: String,
                message: String,
            }
            let input: Input = parse(args)?;
            other_task(turn, &input.task, "commit")?;
            non_empty(&input.message, "提交说明")?;
            ensure!(
                !turn.core.active()?.contains_key(&input.task),
                "目标任务正在运行，请先停止后再提交"
            );
            let preview = turn.core.preview_commit(&input.task)?;
            let target = format!("kernel:vela_workspace_ops.commit:{}", input.task);
            let detail = commit_detail(&input.message, &preview.diff);
            turn.approve_force(call, &target, timeout, detail)?;
            ensure!(
                turn.core.active_turn(turn.task).as_deref() == Some(turn.turn),
                "工具轮次已结束"
            );
            let oid = turn.core.commit(&preview, &input.message)?;
            Ok(receipt(action, &input.task, json!({"commit":oid})))
        }
        "checkpoint" => {
            #[derive(Deserialize)]
            struct Input {
                task: String,
                #[serde(default)]
                restore: bool,
            }
            let input: Input = parse(args)?;
            other_task(
                turn,
                &input.task,
                if input.restore {
                    "checkpoint(restore)"
                } else {
                    "checkpoint"
                },
            )?;
            let target = format!("kernel:vela_workspace_ops.checkpoint:{}", input.task);
            if input.restore {
                let detail = checkpoint_restore_detail(turn, &input.task)?;
                turn.approve_force(call, &target, timeout, detail)?;
            } else {
                turn.approve_force(
                    call,
                    &target,
                    timeout,
                    meta_detail("checkpoint", json!({"task":input.task,"restore":false})),
                )?;
            }
            ensure!(
                turn.core.active_turn(turn.task).as_deref() == Some(turn.turn),
                "工具轮次已结束"
            );
            let reference = turn.core.checkpoint(&input.task, input.restore)?;
            Ok(receipt(
                action,
                &input.task,
                json!({"gitRef":reference,"restored":input.restore}),
            ))
        }
        "verify" => {
            #[derive(Deserialize)]
            struct Input {
                task: String,
                tier: String,
            }
            let input: Input = parse(args)?;
            other_task(turn, &input.task, "verify")?;
            non_empty(&input.tier, "验收级别")?;
            let config = turn
                .core
                .trusted_config(&turn.core.task(&input.task)?.repo)?;
            config
                .verify
                .get(&input.tier)
                .filter(|steps| !steps.is_empty())
                .with_context(|| {
                    format!(
                        "未配置验收级别 {}，请先确认仓库 .vela.yaml 已配置该级别",
                        input.tier
                    )
                })?;
            ensure!(
                !turn.core.active()?.contains_key(&input.task),
                "目标任务正在运行，请先停止后再验收"
            );
            let target = format!("kernel:vela_workspace_ops.verify:{}", input.task);
            let commands = verify_steps_detail(turn, &input.task, &input.tier)?;
            let mut detail = content_detail(
                "verify",
                &format!(
                    "任务 {} 验收级别 {} 将执行：{}",
                    input.task,
                    input.tier,
                    json!(commands)
                ),
            );
            detail["task"] = json!(input.task);
            detail["tier"] = json!(input.tier);
            // 命令原文（含 hooks）只进不落库的 preview；detail 其余字段会
            // 原样写入 permission.request 事件，不得再放 steps（#466 审核 P2）。
            turn.approve_force(call, &target, timeout, detail)?;
            let core = turn.core.clone();
            let task = input.task.clone();
            let tier = input.tier.clone();
            std::thread::spawn(move || {
                if let Err(error) = crate::jobs::verify(core.clone(), task.clone(), tier) {
                    if let Err(record) =
                        core.event(&task, "verify.error", json!({"reason":error.to_string()}))
                    {
                        eprintln!("无法保存验收失败：{record}");
                    }
                }
            });
            Ok(receipt(
                action,
                &input.task,
                json!({"tier":input.tier,"state":"started"}),
            ))
        }
        "repair" => {
            #[derive(Deserialize)]
            struct Input {
                task: String,
                run: String,
            }
            let input: Input = parse(args)?;
            other_task(turn, &input.task, "repair")?;
            non_empty(&input.run, "验收批次 ID")?;
            let target = format!("kernel:vela_workspace_ops.repair:{}", input.task);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail("repair", json!({"task":input.task,"run":input.run})),
            )?;
            turn.core.repair(&input.task, &input.run)?;
            Ok(receipt(action, &input.task, json!({"state":"dispatched"})))
        }
        "review_action" => {
            #[derive(Deserialize)]
            struct Input {
                task: String,
                review_action: String,
            }
            let input: Input = parse(args)?;
            other_task(turn, &input.task, "review_action")?;
            ensure!(
                matches!(
                    input.review_action.as_str(),
                    "review" | "integrate" | "deliver"
                ),
                "review_action 仅支持 review / integrate / deliver"
            );
            ensure!(
                !turn.core.active()?.contains_key(&input.task),
                "目标任务正在运行，请先停止后再执行审查操作"
            );
            let target = format!("kernel:vela_workspace_ops.review_action:{}", input.task);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail(
                    "review_action",
                    json!({"task":input.task,"reviewAction":input.review_action}),
                ),
            )?;
            turn.core.review_action(&input.task, &input.review_action)?;
            Ok(receipt(
                action,
                &input.task,
                json!({"reviewAction":input.review_action,"state":"started"}),
            ))
        }
        _ => bail!("未知 vela_workspace_ops 动作：{action}"),
    }
}

fn workspace_batch(turn: &Turn<'_>, args: &Value, call: &str, timeout: Duration) -> Result<Value> {
    #[derive(Deserialize)]
    struct Input {
        kind: String,
        nodes: Option<Vec<crate::task_graph::TaskGraphNode>>,
        parallel: Option<usize>,
        run: Option<String>,
        revision: Option<u64>,
        node: Option<String>,
    }
    let input: Input = parse(args)?;
    match input.kind.as_str() {
        "read" => {
            approve_read(
                turn,
                call,
                "kernel:vela_workspace_ops.batch_action:read",
                timeout,
                "batch_read",
                json!({}),
            )?;
            Ok(cap_value(json!({
                "batch":turn.core.batch_action(BatchAction::Read)?
            })))
        }
        "start" => {
            let nodes = input.nodes.context("缺少 nodes")?;
            let parallel = input.parallel.context("缺少 parallel")?;
            ensure!(
                (2..=5).contains(&nodes.len()) && (1..=3).contains(&parallel),
                "批量验收需 2–5 个工作树，并发 1–3"
            );
            for task in nodes.iter().map(|node| &node.id) {
                other_task(turn, task, "batch_action(start)")?;
                ensure!(
                    !turn.core.active()?.contains_key(task),
                    "目标任务正在运行：{task}"
                );
            }
            let target = "kernel:vela_workspace_ops.batch_action:start";
            let detail = batch_start_detail(turn, &nodes, parallel)?;
            turn.approve_force(call, target, timeout, detail)?;
            // 批量验收执行本身同步返回结果：校验与运行失败直接抛出，
            // 不让后台线程吞掉异常后工具仍报告「已启动」。
            let batch = turn
                .core
                .batch_action(BatchAction::Start { nodes, parallel })?;
            Ok(cap_value(receipt(
                "batch_action",
                "start",
                json!({"state":"completed","batch":batch}),
            )))
        }
        "retry" => {
            let run = input.run.context("缺少 run")?;
            let revision = input.revision.context("缺少 revision")?;
            let node = input.node.context("缺少 node")?;
            other_task(turn, &node, "batch_action(retry)")?;
            let target = format!("kernel:vela_workspace_ops.batch_action:retry:{run}:{node}");
            let detail = batch_retry_detail(turn, &run, revision, &node)?;
            turn.approve_force(call, &target, timeout, detail)?;
            let batch = turn.core.batch_action(BatchAction::Retry {
                run: run.clone(),
                revision,
                node,
            })?;
            Ok(cap_value(receipt(
                "batch_action",
                &run,
                json!({"state":"completed","batch":batch}),
            )))
        }
        _ => bail!(
            "未知批量验收 kind：{}，仅支持 read / start / retry",
            input.kind
        ),
    }
}

fn catalog(
    turn: &Turn<'_>,
    action: &str,
    args: &Value,
    call: &str,
    timeout: Duration,
) -> Result<Value> {
    match action {
        "repositories" => {
            approve_read(
                turn,
                call,
                "kernel:vela_catalog.repositories",
                timeout,
                "repositories",
                json!({}),
            )?;
            Ok(cap_value(json!({"repositories":turn.core.repositories()?})))
        }
        "local_branch_refs" => {
            #[derive(Deserialize)]
            struct P {
                repo: String,
            }
            let p: P = parse(args)?;
            non_empty(&p.repo, "仓库 ID")?;
            approve_read(
                turn,
                call,
                &format!("kernel:vela_catalog.local_branch_refs:{}", p.repo),
                timeout,
                "local_branch_refs",
                json!({"repo":p.repo}),
            )?;
            Ok(cap_value(
                json!({"branches":turn.core.local_branch_refs(&p.repo)?}),
            ))
        }
        "preview" => {
            #[derive(Deserialize)]
            struct P {
                repo: String,
            }
            let p: P = parse(args)?;
            non_empty(&p.repo, "仓库 ID")?;
            approve_read(
                turn,
                call,
                &format!("kernel:vela_catalog.preview:{}", p.repo),
                timeout,
                "preview",
                json!({"repo":p.repo}),
            )?;
            let (hash, trusted_hash) = turn.core.preview(&p.repo)?;
            Ok(json!({
                "hash":hash,
                "trustedHash":trusted_hash,
                "trusted":hash == trusted_hash,
                "truncated":false
            }))
        }
        "engines" => {
            let mut value = commands::agents(&turn.core.engines()?);
            value["engines"] = value["agents"].take();
            value.as_object_mut().map(|m| m.remove("agents"));
            Ok(cap_value(value))
        }
        "mcp_servers" => {
            let servers: Vec<Value> = turn
                .core
                .mcp_servers()?
                .into_iter()
                .map(|s| json!({"id":s.id,"name":s.name,"preset":s.preset,"status":s.status}))
                .collect();
            Ok(cap_value(json!({"servers":servers})))
        }
        "mcp_templates" => {
            let templates: Vec<Value> = turn
                .core
                .mcp_templates()
                .into_iter()
                .map(|t| json!({"preset":t.preset,"name":t.name}))
                .collect();
            Ok(cap_value(json!({"templates":templates})))
        }
        "register" => {
            #[derive(Deserialize)]
            struct P {
                path: String,
            }
            let p: P = parse(args)?;
            non_empty(&p.path, "仓库路径")?;
            let target = format!("kernel:vela_catalog.register:{}", p.path);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail("register", json!({"path":p.path})),
            )?;
            let id = turn.core.register(std::path::Path::new(&p.path))?;
            Ok(receipt(action, &id, json!({})))
        }
        "trust" => {
            #[derive(Deserialize)]
            struct P {
                repo: String,
                hash: String,
            }
            let p: P = parse(args)?;
            non_empty(&p.repo, "仓库 ID")?;
            non_empty(&p.hash, "配置哈希")?;
            let (current_hash, trusted_hash) = turn.core.preview(&p.repo)?;
            ensure!(
                current_hash == p.hash,
                "仓库配置已变化，请重新 preview 获取最新 hash"
            );
            let target = format!("kernel:vela_catalog.trust:{}", p.repo);
            let detail = trust_detail(turn, &p.repo, &p.hash, &trusted_hash)?;
            turn.approve_force(call, &target, timeout, detail)?;
            turn.core.trust(&p.repo, &p.hash)?;
            Ok(receipt(action, &p.repo, json!({})))
        }
        "add_engine" => {
            #[derive(Deserialize)]
            struct P {
                name: String,
                command: String,
                #[serde(default)]
                args: Vec<String>,
            }
            let p: P = parse(args)?;
            non_empty(&p.name, "引擎名称")?;
            non_empty(&p.command, "引擎命令")?;
            let command = std::path::PathBuf::from(&p.command);
            ensure!(command.is_absolute(), "引擎命令必须为绝对路径");
            let target = format!("kernel:vela_catalog.add_engine:{}", p.name);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail(
                    "add_engine",
                    json!({"name":p.name,"command":p.command,"args":p.args}),
                ),
            )?;
            let id = turn.core.add_engine(&p.name, &command, &p.args)?;
            Ok(receipt(action, &id, json!({})))
        }
        "probe_engine" => {
            #[derive(Deserialize)]
            struct P {
                id: String,
            }
            let p: P = parse(args)?;
            let target = format!("kernel:vela_catalog.probe_engine:{}", p.id);
            let detail = engine_probe_detail(turn, &p.id)?;
            turn.approve_force(call, &target, timeout, detail)?;
            Ok(engine_probe_value(turn.core.probe_engine(&p.id)?))
        }
        "remove_engine" => {
            #[derive(Deserialize)]
            struct P {
                id: String,
            }
            let p: P = parse(args)?;
            let target = format!("kernel:vela_catalog.remove_engine:{}", p.id);
            let engine = turn
                .core
                .engines()?
                .into_iter()
                .find(|engine| engine.id == p.id);
            let detail = meta_detail(
                "remove_engine",
                json!({
                    "id":p.id,
                    "name":engine.as_ref().map(|engine| &engine.name),
                    "command":engine.as_ref().and_then(|engine| engine.command.as_ref()).map(|path| path.display().to_string()),
                    "args":engine.as_ref().map(|engine| &engine.args),
                }),
            );
            turn.approve_force(call, &target, timeout, detail)?;
            turn.core.remove_engine(&p.id)?;
            Ok(receipt(action, &p.id, json!({})))
        }
        "add_mcp_template" => {
            #[derive(Deserialize)]
            struct P {
                preset: String,
            }
            let p: P = parse(args)?;
            let target = format!("kernel:vela_catalog.add_mcp_template:{}", p.preset);
            let detail = mcp_template_detail(turn, &p.preset)?;
            turn.approve_force(call, &target, timeout, detail)?;
            let id = turn.core.add_mcp_template(&p.preset)?;
            Ok(receipt(action, &id, json!({})))
        }
        "probe_mcp" => {
            #[derive(Deserialize)]
            struct P {
                id: String,
            }
            let p: P = parse(args)?;
            let target = format!("kernel:vela_catalog.probe_mcp:{}", p.id);
            let detail = mcp_probe_detail(turn, &p.id)?;
            turn.approve_force(call, &target, timeout, detail)?;
            Ok(mcp_probe_value(turn.core.probe_mcp(&p.id)?))
        }
        "remove_mcp" => {
            #[derive(Deserialize)]
            struct P {
                id: String,
            }
            let p: P = parse(args)?;
            let target = format!("kernel:vela_catalog.remove_mcp:{}", p.id);
            let server = turn
                .core
                .mcp_servers()?
                .into_iter()
                .find(|server| server.id == p.id);
            let detail = meta_detail(
                "remove_mcp",
                json!({
                    "id":p.id,
                    "name":server.as_ref().map(|server| &server.name),
                    "command":server.as_ref().map(|server| server.command.display().to_string()),
                    "args":server.as_ref().map(|server| &server.args),
                }),
            );
            turn.approve_force(call, &target, timeout, detail)?;
            turn.core.remove_mcp(&p.id)?;
            Ok(receipt(action, &p.id, json!({})))
        }
        _ => bail!("未知 vela_catalog 动作：{action}"),
    }
}

fn policy_ops(
    turn: &Turn<'_>,
    action: &str,
    args: &Value,
    call: &str,
    timeout: Duration,
) -> Result<Value> {
    match action {
        "policies" => {
            approve_read(
                turn,
                call,
                "kernel:vela_policy_ops.policies",
                timeout,
                "policies",
                json!({}),
            )?;
            Ok(cap_value(json!({"policies":turn.core.policies()?})))
        }
        "pending_approval" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
            }
            let p: P = parse(args)?;
            read_task(
                turn,
                &p.task,
                "vela_policy_ops.pending_approval",
                call,
                timeout,
            )?;
            if let Some(pending) = turn.core.pending_approval(&p.task)? {
                Ok(json!({
                    "approval":pending_summary(&pending),
                    "truncated":false,
                }))
            } else {
                Ok(json!({"approval":Value::Null,"truncated":false}))
            }
        }
        "set_policy" => {
            #[derive(Deserialize)]
            struct P {
                pattern: String,
                decision: String,
                reason: String,
            }
            let p: P = parse(args)?;
            non_empty(&p.pattern, "策略模式")?;
            non_empty(&p.reason, "策略原因")?;
            ensure!(
                matches!(p.decision.as_str(), "Allow" | "Ask" | "Deny"),
                "无效策略决定"
            );
            let target = format!("kernel:vela_policy_ops.set_policy:{}", p.pattern);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail(
                    "set_policy",
                    json!({"pattern":p.pattern,"decision":p.decision,"reason":p.reason,"globalScope":true}),
                ),
            )?;
            let id = turn.core.set_policy(&p.pattern, &p.decision, &p.reason)?;
            Ok(receipt(action, &id, json!({})))
        }
        "remove_policy" => {
            #[derive(Deserialize)]
            struct P {
                id: String,
            }
            let p: P = parse(args)?;
            let policy = turn
                .core
                .policies()?
                .into_iter()
                .find(|policy| policy["id"] == p.id)
                .with_context(|| format!("策略不存在：{}", p.id))?;
            let target = format!("kernel:vela_policy_ops.remove_policy:{}", p.id);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail(
                    "remove_policy",
                    json!({
                        "id":p.id,
                        "pattern":policy["pattern"],
                        "decision":policy["decision"],
                        "reason":policy["reason"],
                        "scope":policy["scope"],
                    }),
                ),
            )?;
            turn.core.remove_policy(&p.id)?;
            Ok(receipt(action, &p.id, json!({})))
        }
        "decide" => {
            #[derive(Deserialize)]
            struct P {
                request: String,
                choice: String,
            }
            let p: P = parse(args)?;
            decide_request(turn, &p.request, &p.choice, call, timeout)?;
            Ok(receipt(action, &p.request, json!({"choice":p.choice})))
        }
        "decide_builtin_chat" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
                turn: String,
                request: String,
                text: String,
            }
            let p: P = parse(args)?;
            other_task(turn, &p.task, "decide_builtin_chat")?;
            ensure!(
                turn.core.active_turn(&p.task).as_deref() == Some(p.turn.as_str()),
                "目标任务轮次已变化"
            );
            let choice = match p.text.trim() {
                "允许这一次" => "allow_once",
                "会话允许" => "allow_session",
                "拒绝" => "deny",
                _ => bail!("无效审批指令，仅支持：允许这一次 / 会话允许 / 拒绝"),
            };
            let found = find_pending(turn, &p.request)?;
            ensure!(found.task == p.task, "审批不属于指定任务");
            decide_request(turn, &p.request, choice, call, timeout)?;
            Ok(receipt(action, &p.request, json!({"choice":choice})))
        }
        _ => bail!("未知 vela_policy_ops 动作：{action}"),
    }
}

fn find_pending(turn: &Turn<'_>, request: &str) -> Result<crate::Approval> {
    let tasks = turn.core.tasks()?;
    for task in tasks {
        if let Some(pending) = turn.core.pending_approval(&task.id)? {
            if pending.request == request {
                return Ok(pending);
            }
        }
    }
    bail!("审批不存在或已处理：{request}")
}

/// 待审摘要：含原待审 detail 的元数据（kind/哈希/大小/截断与敏感
/// 标记，issue #467），但不含内容预览——工具结果会进 tool.result
/// 的落库 outputPreview，未批准内容不得由此进事件库（#95）；预览
/// 只在 decide 审批卡上给用户核对。detail 缺失时明示 null，
/// allowSessionViaDecide 明示经 decide 能否会话放行（须原待审
/// 允许会话授权、detail 带内容哈希且预览可完整核对）。
fn pending_summary(pending: &crate::Approval) -> Value {
    let detail = pending.detail.as_ref().map(|detail| {
        let mut meta = detail.clone();
        crate::approvals::strip_preview_fields(&mut meta);
        meta
    });
    let sha256 = pending
        .detail
        .as_ref()
        .and_then(|detail| detail["sha256"].as_str());
    json!({
        "task":pending.task,
        "request":pending.request,
        "target":pending.target,
        "rule":pending.rule,
        "reason":pending.reason,
        "session":pending.session,
        "detail":detail,
        "detailPreviewAvailable":pending.detail.as_ref()
            .is_some_and(|detail| detail["preview"].is_string()),
        "allowSessionViaDecide":pending.session
            && sha256.is_some()
            && !crate::approvals::approval_allow_blocked(pending.detail.as_ref()),
    })
}

/// decide 审批卡详情：把原待审的预览/哈希/大小/标记转发进卡面
/// （issue #467），用户核对的正是将被裁决的那份内容，而不是只看
/// target 盲批。预览只驻内存经卡展示，落库时递归剔除（#95）。
/// 卡面 previewTruncated 等门控标记按 decide 卡自身口径：allow 类
/// 选择在出卡前已预检原待审可完整核对；deny 时原预览截断/不可
/// 核对在正文里明示，但不堵住用户批准「拒绝」这一选择。
fn decide_detail(pending: &crate::Approval, choice: &str, effect: &str) -> Value {
    let detail = pending.detail.as_ref();
    let mut lines = vec![
        "裁决其他任务的待审请求".to_owned(),
        format!("选择：{choice}（{effect}）"),
        format!("目标任务：{}", pending.task),
        format!("请求编号：{}", pending.request),
        format!("审批目标：{}", pending.target),
        format!("规则：{}", pending.rule),
        format!("原因：{}", pending.reason),
        format!(
            "原待审会话授权：{}",
            if pending.session {
                "允许"
            } else {
                "不允许"
            }
        ),
    ];
    match detail {
        None => lines.push(
            "原待审没有内容详情：只能按上面的审批目标核对；经 decide 会话放行已禁用（无内容哈希可绑定），需要会话授权请在目标任务的审批卡上操作。"
                .into(),
        ),
        Some(detail) => {
            let mut meta = format!(
                "原待审内容详情：{}",
                detail["kind"].as_str().unwrap_or("未知类型")
            );
            if let Some(bytes) = detail["bytes"].as_u64() {
                meta.push_str(&format!("，{bytes} 字节"));
            }
            if let Some(sha256) = detail["sha256"].as_str() {
                meta.push_str(&format!("，SHA-256 {sha256}"));
            }
            if detail["sensitive"] == true {
                meta.push_str("，敏感操作");
            }
            lines.push(meta);
            if detail["previewTruncated"] == true {
                lines.push("原待审预览已截断，尾部无法核对：只能拒绝，不能允许。".into());
            }
            if detail["unknownSemantics"] == true {
                lines.push("原待审含无法核对的未知字段：只能拒绝，不能允许。".into());
            }
            if detail["previewUnavailable"] == true {
                lines.push("原待审没有可核对的内容预览：只能拒绝，不能允许。".into());
            }
            match detail["preview"].as_str() {
                Some(preview) => {
                    lines.push("--- 原待审内容预览 ---".into());
                    lines.push(preview.to_owned());
                    lines.push("--- 预览结束 ---".into());
                }
                None if detail["previewUnavailable"] != true => lines.push(
                    "原待审预览按设计不上卡（受保护文件按路径与哈希核对）。".into(),
                ),
                None => {}
            }
        }
    }
    let text = lines.join("\n");
    let sensitive = detail.is_none_or(|detail| detail["sensitive"] == true);
    let mut card = crate::content_approval_detail("decide", &text, sensitive);
    // 卡面正文 = 说明行 + 原待审已封顶（2000 字符）的预览，完整
    // 展示不截断：按 2000 字符截断会藏住尾部并按 #413 堵死一切
    // allow，连批准 deny 都做不到。哈希/大小改记原待审的，用户
    // 看到的正是会话授权将绑定的那份内容。
    card["preview"] = json!(text);
    card["previewTruncated"] = json!(false);
    if let Some(detail) = detail {
        if detail["bytes"].is_u64() {
            card["bytes"] = detail["bytes"].clone();
        }
        if detail["sha256"].is_string() {
            card["sha256"] = detail["sha256"].clone();
        }
    }
    card["choice"] = json!(choice);
    card["effect"] = json!(effect);
    card["approval"] = pending_summary(pending);
    card
}

fn decide_request(
    turn: &Turn<'_>,
    request: &str,
    choice: &str,
    call: &str,
    timeout: Duration,
) -> Result<()> {
    ensure!(
        matches!(choice, "allow_once" | "allow_session" | "deny"),
        "无效审批选项，仅支持 allow_once / allow_session / deny"
    );
    let pending = find_pending(turn, request)?;
    let task_id = pending.task.clone();
    ensure!(
        task_id != turn.task,
        "不能通过工具裁决当前任务自身的审批，请用户在审批卡中操作"
    );
    // 出卡前预检（issue #467）：不可执行的 allow 不让用户先盲批
    // 一张 decide 卡再报错。原待审预览截断/不可核对/含未知字段
    // 时只能拒绝（与 decide_from 同口径，#410/#411/#413）。
    if choice != "deny" && crate::approvals::approval_allow_blocked(pending.detail.as_ref()) {
        bail!("原待审没有完整可核对的内容预览，只能拒绝，不能允许");
    }
    if choice == "allow_session" {
        ensure!(pending.session, "此操作不允许会话授权");
        // detail 缺失/无哈希时会话授权只能绑裸 target，用户在
        // decide 卡上无从核对被绑定的内容（issue #467）：禁用，
        // 明示改用 allow_once 或去目标任务审批卡会话放行。
        ensure!(
            pending
                .detail
                .as_ref()
                .is_some_and(|detail| detail["sha256"].is_string()),
            "原待审没有内容详情或内容哈希，经 decide 不能会话放行；请改用 allow_once，或在目标任务的审批卡上会话放行"
        );
    }
    let target = format!("kernel:vela_policy_ops.decide:{task_id}");
    let effect = match choice {
        "allow_session" => {
            format!("会话放行：仅对目标任务 {task_id} 的同一审批目标与同一份内容（哈希见下）生效")
        }
        "allow_once" => "仅放行当前这一笔待审请求".into(),
        _ => "拒绝当前这一笔待审请求".into(),
    };
    turn.approve_force(
        call,
        &target,
        timeout,
        decide_detail(&pending, choice, &effect),
    )?;
    // 卡面核对的必须是实际被裁决的那一笔：等卡期间原待审可能已
    // 被处理、且同 request 编号被新内容复用（kernel-{call} 跨轮
    // 重复），变更即失效，不拿旧卡面批准新内容（issue #467）。
    let current = find_pending(turn, request)?;
    ensure!(
        current.task == pending.task
            && current.target == pending.target
            && current.rule == pending.rule
            && current.reason == pending.reason
            && current.session == pending.session
            && current.detail == pending.detail,
        "审批已变更，请重新核对后再裁决"
    );
    turn.core.decide_for_agent(request, choice)
}

fn memory_skills(
    turn: &Turn<'_>,
    action: &str,
    args: &Value,
    call: &str,
    timeout: Duration,
) -> Result<Value> {
    match action {
        "today" => {
            approve_read(
                turn,
                call,
                "kernel:vela_memory_skills.today",
                timeout,
                "today",
                json!({}),
            )?;
            Ok(cap_string(turn.core.today()?))
        }
        "doctor" => {
            approve_read(
                turn,
                call,
                "kernel:vela_memory_skills.doctor",
                timeout,
                "doctor",
                json!({}),
            )?;
            Ok(cap_value(turn.core.doctor()?))
        }
        "memory_enabled" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
            }
            let p: P = parse(args)?;
            read_task(
                turn,
                &p.task,
                "vela_memory_skills.memory_enabled",
                call,
                timeout,
            )?;
            Ok(json!({"enabled":turn.core.memory_enabled(&p.task)?,"truncated":false}))
        }
        "memory_status" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
                #[serde(default)]
                project: bool,
            }
            let p: P = parse(args)?;
            read_task_bound(
                turn,
                &p.task,
                "vela_memory_skills.memory_status",
                call,
                timeout,
                json!({"project":p.project}),
            )?;
            Ok(serde_json::to_value(
                turn.core.memory_status(&p.task, p.project)?,
            )?)
        }
        "memory" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
                #[serde(default)]
                project: bool,
            }
            let p: P = parse(args)?;
            read_task_bound(
                turn,
                &p.task,
                "vela_memory_skills.memory",
                call,
                timeout,
                json!({"project":p.project}),
            )?;
            Ok(cap_string(turn.core.memory(&p.task, p.project)?))
        }
        "skills" => {
            #[derive(Deserialize)]
            struct P {
                task: Option<String>,
            }
            let p: P = parse(args)?;
            if let Some(task) = p.task.as_deref() {
                read_task(turn, task, "vela_memory_skills.skills", call, timeout)?;
            }
            Ok(
                json!({"skills":commands::skills(&turn.core.skills(p.task.as_deref())?)["skills"],"truncated":false}),
            )
        }
        "preview_skill" => {
            #[derive(Deserialize)]
            struct P {
                name: String,
            }
            let p: P = parse(args)?;
            non_empty(&p.name, "技能名称")?;
            approve_read(
                turn,
                call,
                &format!("kernel:vela_memory_skills.preview_skill:{}", p.name),
                timeout,
                "preview_skill",
                json!({"name":p.name}),
            )?;
            Ok(cap_value(serde_json::to_value(
                turn.core.preview_skill(&p.name)?,
            )?))
        }
        "preview_skill_install" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
                name: String,
                target: String,
            }
            let p: P = parse(args)?;
            let task = read_task_bound(
                turn,
                &p.task,
                "vela_memory_skills.preview_skill_install",
                call,
                timeout,
                json!({"name":p.name,"target":p.target}),
            )?;
            Ok(cap_value(serde_json::to_value(
                turn.core.preview_skill_install(task, &p.name, &p.target)?,
            )?))
        }
        "set_memory" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
                enabled: bool,
            }
            let p: P = parse(args)?;
            let target = format!("kernel:vela_memory_skills.set_memory:{}", p.task);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail("set_memory", json!({"task":p.task,"enabled":p.enabled})),
            )?;
            turn.core.set_memory(&p.task, p.enabled)?;
            Ok(receipt(action, &p.task, json!({"enabled":p.enabled})))
        }
        "save_memory" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
                #[serde(default)]
                project: bool,
                expected: String,
                content: String,
            }
            let p: P = parse(args)?;
            // 现查写入目标（issue #477）：Bot 任务落 Bot 作用域，
            // 已删除 Bot 的任务在此直接拒绝、不出审批卡；审批
            // 卡面与回执都带实际路径，用户能核对写到哪一层。
            let location = turn.core.memory_location(&p.task, p.project)?;
            let target = format!("kernel:vela_memory_skills.save_memory:{}", p.task);
            let mut detail = content_detail("save_memory", &p.content);
            let expected = content_detail("memory_expected", &p.expected);
            detail["task"] = json!(p.task);
            detail["project"] = json!(p.project);
            detail["location"] = json!(location);
            detail["expectedBytes"] = expected["bytes"].clone();
            detail["expectedSha256"] = expected["sha256"].clone();
            turn.approve_force(call, &target, timeout, detail)?;
            turn.core
                .save_memory(&p.task, p.project, &p.expected, &p.content)?;
            Ok(receipt(
                action,
                &p.task,
                json!({"project":p.project,"location":location}),
            ))
        }
        "set_skill_enabled" => {
            #[derive(Deserialize)]
            struct P {
                task: Option<String>,
                name: String,
                enabled: Option<bool>,
            }
            let p: P = parse(args)?;
            let target = format!("kernel:vela_memory_skills.set_skill_enabled:{}", p.name);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail(
                    "set_skill_enabled",
                    json!({"task":p.task,"name":p.name,"enabled":p.enabled}),
                ),
            )?;
            turn.core
                .set_skill_enabled(p.task.as_deref(), &p.name, p.enabled)?;
            Ok(receipt(action, &p.name, json!({})))
        }
        "trust_skill" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
                name: String,
                digest: Option<String>,
            }
            let p: P = parse(args)?;
            let target = format!("kernel:vela_memory_skills.trust_skill:{}", p.name);
            let detail = trust_skill_detail(turn, &p.task, &p.name, p.digest.as_deref());
            turn.approve_force(call, &target, timeout, detail)?;
            turn.core
                .trust_skill(&p.task, &p.name, p.digest.as_deref())?;
            Ok(receipt(action, &p.name, json!({})))
        }
        "generate_skill" => {
            let target = "kernel:vela_memory_skills.generate_skill";
            turn.approve_force(
                call,
                target,
                timeout,
                content_detail(
                    "generate_skill",
                    "在 Vela 数据目录生成本地 vela 技能提示词与清单，不改变仓库工作树",
                ),
            )?;
            turn.core.generate_skill()?;
            Ok(receipt(action, "vela", json!({})))
        }
        "skill_feedback" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
                activation: i64,
                useful: bool,
            }
            let p: P = parse(args)?;
            let target = format!("kernel:vela_memory_skills.skill_feedback:{}", p.task);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail(
                    "skill_feedback",
                    json!({"task":p.task,"activation":p.activation,"useful":p.useful}),
                ),
            )?;
            turn.core.skill_feedback(&p.task, p.activation, p.useful)?;
            Ok(receipt(action, &p.task, json!({})))
        }
        "install_skill" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
                preview: crate::SkillInstallPreview,
            }
            let p: P = parse(args)?;
            let target = format!("kernel:vela_memory_skills.install_skill:{}", p.preview.name);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail(
                    "install_skill",
                    json!({
                        "task":p.task,
                        "name":p.preview.name,
                        "version":p.preview.version,
                        "source":p.preview.source,
                        "target":p.preview.target,
                        "destination":p.preview.destination,
                        "digest":p.preview.digest,
                        "files":p.preview.files,
                        "totalBytes":p.preview.total_bytes,
                    }),
                ),
            )?;
            let status = turn.core.install_skill(&p.task, p.preview)?;
            Ok(receipt(action, "skill", json!({"status":status})))
        }
        _ => bail!("未知 vela_memory_skills 动作：{action}"),
    }
}

fn terminal_ops(
    turn: &Turn<'_>,
    action: &str,
    args: &Value,
    call: &str,
    timeout: Duration,
) -> Result<Value> {
    #[cfg(not(windows))]
    {
        let _ = (turn, action, args, call, timeout);
        bail!("WSL 不支持 Windows ConPTY");
    }
    #[cfg(windows)]
    match action {
        "snapshot" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
            }
            let p: P = parse(args)?;
            let task = read_task(turn, &p.task, "vela_terminal_ops.snapshot", call, timeout)?;
            Ok(cap_string(turn.core.terminal_snapshot(task)?))
        }
        "frame" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
            }
            let p: P = parse(args)?;
            let task = read_task(turn, &p.task, "vela_terminal_ops.frame", call, timeout)?;
            Ok(cap_value(serde_json::to_value(
                turn.core.terminal_frame(task)?,
            )?))
        }
        "open" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
                #[serde(default = "default_rows")]
                rows: u16,
                #[serde(default = "default_cols")]
                cols: u16,
            }
            fn default_rows() -> u16 {
                24
            }
            fn default_cols() -> u16 {
                80
            }
            let p: P = parse(args)?;
            other_task(turn, &p.task, "terminal_open")?;
            ensure!(
                (1..=500).contains(&p.rows) && (1..=500).contains(&p.cols),
                "终端尺寸无效"
            );
            let target = format!("kernel:vela_terminal_ops.open:{}", p.task);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail(
                    "terminal_open",
                    json!({"task":p.task,"rows":p.rows,"cols":p.cols}),
                ),
            )?;
            let pid = turn.core.terminal_open(&p.task, p.rows, p.cols)?;
            Ok(receipt(action, &p.task, json!({"pid":pid})))
        }
        "write" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
                data: String,
            }
            let p: P = parse(args)?;
            other_task(turn, &p.task, "terminal_write")?;
            let target = format!("kernel:vela_terminal_ops.write:{}", p.task);
            turn.approve_force(
                call,
                &target,
                timeout,
                content_detail("terminal_write", &p.data),
            )?;
            turn.core.terminal_write(&p.task, p.data.as_bytes())?;
            Ok(receipt(action, &p.task, json!({"bytes":p.data.len()})))
        }
        "resize" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
                rows: u16,
                cols: u16,
            }
            let p: P = parse(args)?;
            other_task(turn, &p.task, "terminal_resize")?;
            ensure!(
                (1..=500).contains(&p.rows) && (1..=500).contains(&p.cols),
                "终端尺寸无效"
            );
            let target = format!("kernel:vela_terminal_ops.resize:{}", p.task);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail(
                    "terminal_resize",
                    json!({"task":p.task,"rows":p.rows,"cols":p.cols}),
                ),
            )?;
            turn.core.terminal_resize(&p.task, p.rows, p.cols)?;
            Ok(receipt(action, &p.task, json!({})))
        }
        "close" => {
            #[derive(Deserialize)]
            struct P {
                task: String,
                #[serde(default = "default_reason")]
                reason: String,
            }
            fn default_reason() -> String {
                "Agent 关闭终端".into()
            }
            let p: P = parse(args)?;
            other_task(turn, &p.task, "terminal_close")?;
            let target = format!("kernel:vela_terminal_ops.close:{}", p.task);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail("terminal_close", json!({"task":p.task,"reason":p.reason})),
            )?;
            let closed = turn.core.terminal_close(&p.task, &p.reason)?;
            Ok(receipt(action, &p.task, json!({"closed":closed})))
        }
        _ => bail!("未知 vela_terminal_ops 动作：{action}"),
    }
}

fn ops_status(
    turn: &Turn<'_>,
    action: &str,
    _args: &Value,
    call: &str,
    timeout: Duration,
) -> Result<Value> {
    match action {
        "revision" => Ok(json!({"revision":turn.core.revision(),"truncated":false})),
        "status" => {
            let series = turn.core.kernel_usage_series(turn.task)?;
            let durations = observability::tool_durations(&*turn.core.db()?, turn.task)?;
            Ok(json!({
                "engine":crate::kernel::ENGINE_ID,
                "tools":crate::kernel::tools_for(turn.core, &turn.core.repo(&turn.core.task(turn.task)?.repo)?)?.len(),
                "usage":{
                    "turns":series.len(),
                    "input":series.iter().map(|v| v["input"].as_u64().unwrap_or(0)).sum::<u64>(),
                    "cached":series.iter().map(|v| v["cached"].as_u64().unwrap_or(0)).sum::<u64>(),
                },
                "toolDurations":durations,
                "truncated":false,
            }))
        }
        "compact" => {
            // 当前轮次仍在执行，直接落 kernel.compacted 只影响后续轮次历史读取。
            let history = turn.history()?;
            let target = format!("kernel:vela_ops_status.compact:{}", turn.task);
            turn.approve_force(
                call,
                &target,
                timeout,
                meta_detail("compact", json!({"removed":history.len()})),
            )?;
            let repo = turn.core.repo(&turn.core.task(turn.task)?.repo)?;
            let tools = crate::kernel::tools_for(turn.core, &repo)?;
            let preserved = crate::kernel::context_prefix(turn.cwd, &tools)?.len();
            turn.core.event(
                turn.task,
                "kernel.compacted",
                json!({
                    "turnId":turn.turn,
                    "mode":"truncate",
                    "summary":Value::Null,
                    "removed":history.len(),
                    "preserved":preserved,
                    "historyRetainedOnDisk":true,
                    "reason":"agent_tool",
                }),
            )?;
            Ok(receipt(
                action,
                turn.task,
                json!({"removedMessages":history.len()}),
            ))
        }
        _ => bail!("未知 vela_ops_status 动作：{action}"),
    }
}

fn task_control_variants() -> Vec<Value> {
    let task = task_prop("目标任务 ID，不能是当前任务");
    let text = json!({"type":"string","minLength":1});
    vec![
        action_variant(
            "prompt",
            json!({"task":task,"text":text}),
            &["task", "text"],
        ),
        action_variant("steer", json!({"task":task,"text":text}), &["task", "text"]),
        action_variant("queue", json!({"task":task,"text":text}), &["task", "text"]),
        action_variant("stop", json!({"task":task}), &["task"]),
        action_variant("sleep", json!({"task":task}), &["task"]),
        action_variant("wake", json!({"task":task}), &["task"]),
        action_variant("archive", json!({"task":task}), &["task"]),
        action_variant("cancel", json!({"task":task}), &["task"]),
    ]
}

fn workspace_ops_variants() -> Vec<Value> {
    let task = task_prop("目标任务 ID");
    vec![
        action_variant("preview_commit", json!({"task":task}), &["task"]),
        action_variant(
            "commit",
            json!({"task":task,"message":{"type":"string","minLength":1}}),
            &["task", "message"],
        ),
        action_variant(
            "checkpoint",
            json!({"task":task,"restore":{"type":"boolean","default":false}}),
            &["task"],
        ),
        action_variant(
            "verify",
            json!({"task":task,"tier":{"type":"string","minLength":1}}),
            &["task", "tier"],
        ),
        action_variant(
            "repair",
            json!({"task":task,"run":{"type":"string","minLength":1}}),
            &["task", "run"],
        ),
        action_variant(
            "evidence_index",
            json!({"task":task,"run":{"type":"string"},"step":{"type":"integer","minimum":0}}),
            &["task", "run", "step"],
        ),
        action_variant(
            "evidence",
            json!({"task":task,"run":{"type":"string"},"step":{"type":"integer","minimum":0},"name":{"type":"string"}}),
            &["task", "run", "step", "name"],
        ),
        action_variant(
            "review_action",
            json!({"task":task,"review_action":{"type":"string","enum":["review","integrate","deliver"]}}),
            &["task", "review_action"],
        ),
        action_variant("integration_preflight", json!({"task":task}), &["task"]),
        action_variant(
            "batch_action",
            json!({
                "kind":{"type":"string","enum":["read","start","retry"]},
                "nodes":{"type":"array","items":{"type":"object"}},
                "parallel":{"type":"integer","minimum":1,"maximum":3},
                "run":{"type":"string"},
                "revision":{"type":"integer","minimum":0},
                "node":{"type":"string"}
            }),
            &["kind"],
        ),
    ]
}

fn catalog_variants() -> Vec<Value> {
    let repo = json!({"type":"string","minLength":1});
    let id = json!({"type":"string","minLength":1});
    let name = json!({"type":"string","minLength":1});
    vec![
        action_variant("repositories", json!({}), &[]),
        action_variant(
            "register",
            json!({"path":{"type":"string","minLength":1}}),
            &["path"],
        ),
        action_variant("preview", json!({"repo":repo}), &["repo"]),
        action_variant(
            "trust",
            json!({"repo":repo,"hash":{"type":"string","minLength":1}}),
            &["repo", "hash"],
        ),
        action_variant("local_branch_refs", json!({"repo":repo}), &["repo"]),
        action_variant("engines", json!({}), &[]),
        action_variant(
            "add_engine",
            json!({"name":name,"command":{"type":"string","minLength":1},"args":{"type":"array","items":{"type":"string"}}}),
            &["name", "command"],
        ),
        action_variant("probe_engine", json!({"id":id}), &["id"]),
        action_variant("remove_engine", json!({"id":id}), &["id"]),
        action_variant("mcp_servers", json!({}), &[]),
        action_variant("mcp_templates", json!({}), &[]),
        action_variant("add_mcp_template", json!({"preset":name}), &["preset"]),
        action_variant("probe_mcp", json!({"id":id}), &["id"]),
        action_variant("remove_mcp", json!({"id":id}), &["id"]),
    ]
}

fn policy_ops_variants() -> Vec<Value> {
    vec![
        action_variant("policies", json!({}), &[]),
        action_variant(
            "set_policy",
            json!({
                "pattern":{"type":"string","minLength":1},
                "decision":{"type":"string","enum":["Allow","Ask","Deny"]},
                "reason":{"type":"string","minLength":1}
            }),
            &["pattern", "decision", "reason"],
        ),
        action_variant(
            "remove_policy",
            json!({"id":{"type":"string","minLength":1}}),
            &["id"],
        ),
        action_variant(
            "pending_approval",
            json!({"task":{"type":"string","minLength":1}}),
            &["task"],
        ),
        action_variant(
            "decide",
            json!({
                "request":{"type":"string","minLength":1},
                "choice":{"type":"string","enum":["allow_once","allow_session","deny"]}
            }),
            &["request", "choice"],
        ),
        action_variant(
            "decide_builtin_chat",
            json!({
                "task":{"type":"string","minLength":1},
                "turn":{"type":"string","minLength":1},
                "request":{"type":"string","minLength":1},
                "text":{"type":"string"}
            }),
            &["task", "turn", "request", "text"],
        ),
    ]
}

fn memory_skills_variants() -> Vec<Value> {
    let task = task_prop("目标任务 ID");
    vec![
        action_variant("today", json!({}), &[]),
        action_variant("doctor", json!({}), &[]),
        action_variant("memory_enabled", json!({"task":task}), &["task"]),
        action_variant(
            "memory_status",
            json!({"task":task,"project":{"type":"boolean","default":false}}),
            &["task"],
        ),
        action_variant(
            "memory",
            json!({"task":task,"project":{"type":"boolean","default":false}}),
            &["task"],
        ),
        action_variant(
            "set_memory",
            json!({"task":task,"enabled":{"type":"boolean"}}),
            &["task", "enabled"],
        ),
        action_variant(
            "save_memory",
            json!({"task":task,"project":{"type":"boolean","default":false},"expected":{"type":"string"},"content":{"type":"string"}}),
            &["task", "expected", "content"],
        ),
        action_variant("skills", json!({"task":{"type":"string"}}), &[]),
        action_variant(
            "preview_skill",
            json!({"name":{"type":"string"}}),
            &["name"],
        ),
        action_variant(
            "set_skill_enabled",
            json!({"task":{"type":"string"},"name":{"type":"string"},"enabled":{"type":["boolean","null"]}}),
            &["name", "enabled"],
        ),
        action_variant(
            "trust_skill",
            json!({"task":task,"name":{"type":"string"},"digest":{"type":["string","null"]}}),
            &["task", "name", "digest"],
        ),
        action_variant("generate_skill", json!({}), &[]),
        action_variant(
            "skill_feedback",
            json!({"task":task,"activation":{"type":"integer"},"useful":{"type":"boolean"}}),
            &["task", "activation", "useful"],
        ),
        action_variant(
            "preview_skill_install",
            json!({"task":task,"name":{"type":"string"},"target":{"type":"string","enum":["agents","claude"]}}),
            &["task", "name", "target"],
        ),
        action_variant(
            "install_skill",
            json!({"task":task,"preview":{"type":"object"}}),
            &["task", "preview"],
        ),
    ]
}

fn terminal_ops_variants() -> Vec<Value> {
    let task = task_prop("目标任务 ID");
    vec![
        action_variant(
            "open",
            json!({"task":task,"rows":{"type":"integer","minimum":1,"maximum":500,"default":24},"cols":{"type":"integer","minimum":1,"maximum":500,"default":80}}),
            &["task"],
        ),
        action_variant(
            "write",
            json!({"task":task,"data":{"type":"string","description":"要写入终端的 UTF-8 文本，回车用 \\r"}}),
            &["task", "data"],
        ),
        action_variant(
            "resize",
            json!({"task":task,"rows":{"type":"integer","minimum":1,"maximum":500},"cols":{"type":"integer","minimum":1,"maximum":500}}),
            &["task", "rows", "cols"],
        ),
        action_variant("snapshot", json!({"task":task}), &["task"]),
        action_variant("frame", json!({"task":task}), &["task"]),
        action_variant(
            "close",
            json!({"task":task,"reason":{"type":"string"}}),
            &["task"],
        ),
    ]
}

fn ops_status_variants() -> Vec<Value> {
    vec![
        action_variant("status", json!({}), &[]),
        action_variant("compact", json!({}), &[]),
        action_variant("revision", json!({}), &[]),
    ]
}

pub(super) const TOOLS: &[ToolEntry] = &[
    ToolEntry::new(
        "vela_task_control",
        "操控其他 Vela 任务：prompt 派发新指令、steer 插话、queue 排队、stop 停止、sleep 休眠、wake 唤醒、archive 归档、cancel 取消。不能作用于当前任务，每次执行均需用户确认。",
        |_| domain_schema(task_control_variants()),
        Binding::Product(run_product),
    ),
    ToolEntry::new(
        "vela_workspace_ops",
        "查询或执行工作树提交、检查点、验收、证据、集成预检与审查操作。提交/检查点/验收/修复/审查/批量写不能作用于当前任务；批量验收通过 kind 传 read、start 或 retry。",
        |_| domain_schema(workspace_ops_variants()),
        Binding::Product(run_product),
    ),
    ToolEntry::new(
        "vela_catalog",
        "查询或管理 Vela 仓库、引擎与 MCP 服务：注册/信任仓库、添加/探针/删除引擎、从模板添加/探针/删除 MCP。敏感目录读取、引擎与 MCP 探针、信任仓库与删除操作每次需用户确认。",
        |_| domain_schema(catalog_variants()),
        Binding::Product(run_product),
    ),
    ToolEntry::new(
        "vela_policy_ops",
        "查询全局策略与待审请求，新增/删除全局策略或代为裁决其他任务的审批。策略与目标任务的待审详情读取、修改策略与审批裁决强制每次用户确认；不能裁决当前任务自身的审批。",
        |_| domain_schema(policy_ops_variants()),
        Binding::Product(run_product),
    ),
    ToolEntry::new(
        "vela_memory_skills",
        "查看今日动态、体检与记忆/技能配置，开关会话记忆、保存记忆、管理技能启停/信任/安装。今日动态、体检、技能预览与其他任务记忆读取、保存记忆、信任技能与安装技能需用户确认；日常记忆提议优先用 memory_suggest。",
        |_| domain_schema(memory_skills_variants()),
        Binding::Product(run_product),
    ),
    ToolEntry::new(
        "vela_terminal_ops",
        "操控其他本地任务的 Windows ConPTY 终端：open 打开、write 写入、resize 调整大小、snapshot 快照、frame 画面帧、close 关闭。WSL 环境不支持；write 每次需用户确认。",
        |_| domain_schema(terminal_ops_variants()),
        Binding::Product(run_product),
    ),
    ToolEntry::new(
        "vela_ops_status",
        "查看内核上下文用量与工具耗时统计（status）、核心修订号（revision），或压缩后续轮次的历史上下文（compact）。",
        |_| domain_schema(ops_status_variants()),
        Binding::Product(run_product),
    ),
];
