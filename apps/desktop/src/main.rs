#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod github_checks;
mod startup_error;

use anyhow::{Context, Result};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, WindowEvent,
};
use vela_core::{
    bridge::Endpoint, workspace::CommitPreview, Core, Engine, Event, EvidenceEntry, McpServer,
    McpTemplate, MemorySave, MemoryStatus, Repository, SkillInstallPreview, SkillPreview,
    SkillStatus, Task,
};

/// 当前环境的名字、endpoint 与代次必须作为一个整体捕获/替换：
/// 分开加锁时，切换瞬间读到的名字与数据可能来自不同环境（issue #93）。
struct CurrentEnvironment<T> {
    name: String,
    endpoint: Arc<T>,
    generation: u64,
}

struct EnvironmentSlot<T> {
    current: Mutex<CurrentEnvironment<T>>,
}

impl<T> EnvironmentSlot<T> {
    fn new(name: String, endpoint: Arc<T>) -> Self {
        Self {
            current: Mutex::new(CurrentEnvironment {
                name,
                endpoint,
                generation: 0,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CurrentEnvironment<T>> {
        self.current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 原子捕获 (名字, endpoint, 代次)：三者必然属于同一次切换。
    fn capture(&self) -> (String, Arc<T>, u64) {
        let current = self.lock();
        (
            current.name.clone(),
            current.endpoint.clone(),
            current.generation,
        )
    }

    fn endpoint(&self) -> Arc<T> {
        self.lock().endpoint.clone()
    }

    /// 原子替换名字与 endpoint 并递增代次，返回新 endpoint。
    fn swap(&self, name: String, endpoint: Arc<T>) -> Arc<T> {
        let mut current = self.lock();
        current.name = name;
        current.endpoint = endpoint.clone();
        current.generation += 1;
        endpoint
    }
}

struct AppState {
    home: PathBuf,
    local: Arc<Core>,
    environment: EnvironmentSlot<Endpoint>,
    #[cfg(windows)]
    mcp_pipe: Mutex<Option<vela_core::mcp_pipe::Server>>,
    mcp_error: Mutex<Option<String>>,
}

impl AppState {
    fn new(home: PathBuf) -> Result<Self> {
        let local = Core::open(home.clone())?;
        let endpoint = Arc::new(Endpoint::Local(local.clone()));
        #[cfg(windows)]
        let (mcp_pipe, mcp_error) =
            match vela_core::mcp_pipe::Server::start(&home, endpoint.clone()) {
                Ok(server) => (Some(server), None),
                Err(error) => (None, Some(format!("{error:#}"))),
            };
        #[cfg(not(windows))]
        let mcp_error = Some("当前平台不支持 Windows Named Pipe 写入通道".into());
        Ok(Self {
            home,
            local,
            environment: EnvironmentSlot::new(String::new(), endpoint),
            #[cfg(windows)]
            mcp_pipe: Mutex::new(mcp_pipe),
            mcp_error: Mutex::new(mcp_error),
        })
    }

    fn endpoint(&self) -> Arc<Endpoint> {
        self.environment.endpoint()
    }

    fn swap(&self, name: String, endpoint: Arc<Endpoint>) {
        let endpoint = self.environment.swap(name, endpoint);
        #[cfg(windows)]
        if let Ok(pipe) = self.mcp_pipe.lock() {
            if let Some(server) = pipe.as_ref() {
                server.switch(endpoint);
            }
        }
        #[cfg(not(windows))]
        drop(endpoint);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EnvironmentInfo {
    home: String,
    environment: String,
    /// 每次环境切换递增；与同一次快照内的数据必然同代（issue #93）。
    generation: u64,
    distros: Vec<String>,
    distro_error: Option<String>,
    disconnected: bool,
    mcp_error: Option<String>,
    version: String,
}

/// 单次刷新快照：环境信息与全部列表来自同一次原子捕获的 endpoint，
/// 切换发生在查询期间时整份快照仍属于捕获时的环境（issue #93）。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    environment: EnvironmentInfo,
    repositories: Vec<Repository>,
    tasks: Vec<Task>,
    engines: Vec<Engine>,
    mcp_servers: Vec<McpServer>,
    mcp_templates: Vec<McpTemplate>,
}

async fn run<T, F>(app: &AppHandle, f: F) -> std::result::Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(Arc<Endpoint>) -> Result<T> + Send + 'static,
{
    let endpoint = app.state::<AppState>().endpoint();
    tauri::async_runtime::spawn_blocking(move || f(endpoint))
        .await
        .map_err(|error| format!("后台任务失败：{error}"))?
        .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
fn vela_preview_task_graph(
    nodes: Vec<vela_core::task_graph::TaskGraphNode>,
) -> std::result::Result<vela_core::task_graph::TaskGraphPreview, String> {
    vela_core::task_graph::preview_task_graph(&nodes).map_err(|error| error.to_string())
}

// Deliberately no AppHandle or AppState: this command cannot reach a workspace or production DB.
#[tauri::command]
async fn vela_preview_scheduler_recovery(
    nodes: Vec<vela_core::task_graph::TaskGraphNode>,
) -> std::result::Result<vela_core::scheduler_rehearsal::SchedulerRecoveryPreview, String> {
    tauri::async_runtime::spawn_blocking(move || {
        vela_core::scheduler_rehearsal::preview_scheduler_recovery(nodes)
    })
    .await
    .map_err(|_| "无法完成离线演练".to_string())?
    .map_err(|error| error.to_string())
}

fn environment_info(
    state: &AppState,
    name: String,
    endpoint: &Endpoint,
    generation: u64,
) -> EnvironmentInfo {
    #[cfg(windows)]
    let (distros, distro_error) = match vela_core::bridge::distributions() {
        Ok(names) => (names, None),
        Err(error) => (Vec::new(), Some(format!("{error:#}"))),
    };
    #[cfg(not(windows))]
    let (distros, distro_error) = (Vec::new(), None);
    EnvironmentInfo {
        home: state.home.to_string_lossy().to_string(),
        environment: name,
        generation,
        distros,
        distro_error,
        disconnected: endpoint.disconnected(),
        mcp_error: state.mcp_error.lock().ok().and_then(|value| value.clone()),
        version: vela_core::VERSION.into(),
    }
}

#[tauri::command]
fn vela_environment(app: AppHandle) -> EnvironmentInfo {
    let state = app.state::<AppState>();
    let (name, endpoint, generation) = state.environment.capture();
    environment_info(&state, name, &endpoint, generation)
}

#[tauri::command]
async fn vela_snapshot(app: AppHandle) -> std::result::Result<Snapshot, String> {
    let state = app.state::<AppState>();
    // 先原子捕获再查询：名字、代次与全部列表同属一个环境，
    // 查询期间发生切换也不会拼出跨环境混合快照。
    let (name, endpoint, generation) = state.environment.capture();
    let environment = environment_info(&state, name, &endpoint, generation);
    tauri::async_runtime::spawn_blocking(move || -> Result<Snapshot> {
        Ok(Snapshot {
            environment,
            repositories: endpoint.repositories()?,
            tasks: endpoint.tasks()?,
            engines: endpoint.engines()?,
            mcp_servers: endpoint.mcp_servers()?,
            mcp_templates: endpoint.mcp_templates()?,
        })
    })
    .await
    .map_err(|error| format!("后台任务失败：{error}"))?
    .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
async fn vela_repositories(app: AppHandle) -> std::result::Result<Vec<Repository>, String> {
    run(&app, |endpoint| endpoint.repositories()).await
}

#[tauri::command]
async fn vela_tasks(app: AppHandle) -> std::result::Result<Vec<Task>, String> {
    run(&app, |endpoint| endpoint.tasks()).await
}

#[tauri::command]
async fn vela_engines(app: AppHandle) -> std::result::Result<Vec<Engine>, String> {
    run(&app, |endpoint| endpoint.engines()).await
}

#[tauri::command]
async fn vela_mcp_servers(app: AppHandle) -> std::result::Result<Vec<McpServer>, String> {
    run(&app, |endpoint| endpoint.mcp_servers()).await
}

#[tauri::command]
async fn vela_mcp_templates(app: AppHandle) -> std::result::Result<Vec<McpTemplate>, String> {
    run(&app, |endpoint| endpoint.mcp_templates()).await
}

#[tauri::command]
async fn vela_revision(app: AppHandle) -> std::result::Result<u64, String> {
    run(&app, |endpoint| endpoint.revision()).await
}

#[tauri::command]
async fn vela_register(app: AppHandle, path: String) -> std::result::Result<String, String> {
    run(&app, move |endpoint| endpoint.register(Path::new(&path))).await
}

#[tauri::command]
async fn vela_preview(
    app: AppHandle,
    repo: String,
) -> std::result::Result<(String, String), String> {
    run(&app, move |endpoint| endpoint.preview(&repo)).await
}

#[tauri::command]
async fn vela_trust(app: AppHandle, repo: String, hash: String) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.trust(&repo, &hash)).await
}

#[tauri::command]
async fn vela_local_branch_refs(
    app: AppHandle,
    repo: String,
) -> std::result::Result<Vec<String>, String> {
    run(&app, move |endpoint| endpoint.local_branch_refs(&repo)).await
}

#[tauri::command]
async fn vela_create_task(
    app: AppHandle,
    repo: String,
    title: String,
    managed: bool,
    engine: Option<String>,
    base_ref: Option<String>,
) -> std::result::Result<String, String> {
    run(&app, move |endpoint| {
        let engine = engine.as_deref().filter(|value| !value.is_empty());
        if let Some(base_ref) = base_ref.as_deref() {
            return endpoint.create_at_branch(&repo, &title, managed, engine, base_ref);
        }
        match engine {
            Some(engine) => endpoint.create_with_engine(&repo, &title, managed, Some(engine)),
            None => endpoint.create(&repo, &title, managed),
        }
    })
    .await
}

#[tauri::command]
async fn vela_prompt(
    app: AppHandle,
    task: String,
    text: String,
) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.prompt(&task, &text)).await
}

#[tauri::command]
async fn vela_steer(app: AppHandle, task: String, text: String) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.steer(&task, &text)).await
}

#[tauri::command]
async fn vela_queue(app: AppHandle, task: String, text: String) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.queue(&task, &text)).await
}

#[tauri::command]
async fn vela_stop(app: AppHandle, task: String) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.stop(&task)).await
}

#[tauri::command]
async fn vela_sleep(app: AppHandle, task: String) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.sleep(&task)).await
}

#[tauri::command]
async fn vela_wake(app: AppHandle, task: String) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.wake(&task)).await
}

#[tauri::command]
async fn vela_archive(app: AppHandle, task: String) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.archive(&task)).await
}

/// 待审项内容预览只经此命令给 GUI，不落事件库（issue #95）。
#[tauri::command]
async fn vela_pending_approval(
    app: AppHandle,
    task: String,
) -> std::result::Result<Option<vela_core::Approval>, String> {
    run(&app, move |endpoint| endpoint.pending_approval(&task)).await
}

#[tauri::command]
async fn vela_decide(
    app: AppHandle,
    request: String,
    choice: String,
) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.decide(&request, &choice)).await
}

#[tauri::command]
async fn vela_decide_builtin_chat(
    app: AppHandle,
    task: String,
    turn: String,
    request: String,
    text: String,
) -> std::result::Result<(), String> {
    run(&app, move |endpoint| {
        endpoint.decide_builtin_chat(&task, &turn, &request, &text)
    })
    .await
}

#[tauri::command]
async fn vela_events(
    app: AppHandle,
    task: String,
    cursor: i64,
) -> std::result::Result<Vec<Event>, String> {
    run(&app, move |endpoint| endpoint.events(&task, cursor)).await
}

#[tauri::command]
async fn vela_diff(app: AppHandle, task: String) -> std::result::Result<String, String> {
    run(&app, move |endpoint| endpoint.diff(&task)).await
}

#[tauri::command]
async fn vela_preview_commit(
    app: AppHandle,
    task: String,
) -> std::result::Result<CommitPreview, String> {
    run(&app, move |endpoint| endpoint.preview_commit(&task)).await
}

#[tauri::command]
async fn vela_commit(
    app: AppHandle,
    preview: CommitPreview,
    message: String,
) -> std::result::Result<String, String> {
    run(&app, move |endpoint| endpoint.commit(&preview, &message)).await
}

#[tauri::command]
async fn vela_checkpoint(
    app: AppHandle,
    task: String,
    restore: bool,
) -> std::result::Result<String, String> {
    run(&app, move |endpoint| endpoint.checkpoint(&task, restore)).await
}

#[tauri::command]
async fn vela_verification_batch(
    app: AppHandle,
    action: BatchAction,
) -> std::result::Result<Option<vela_core::verification_batch::VerificationBatch>, String> {
    let endpoint = app.state::<AppState>().endpoint();
    run_local_batch(endpoint, action)
        .await
        .map_err(|error| format!("{error:#}"))
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum BatchAction {
    Read,
    Start {
        nodes: Vec<vela_core::task_graph::TaskGraphNode>,
        parallel: usize,
    },
    Retry {
        run: String,
        revision: u64,
        node: String,
    },
}

async fn run_local_batch(
    endpoint: Arc<Endpoint>,
    action: BatchAction,
) -> Result<Option<vela_core::verification_batch::VerificationBatch>> {
    let Endpoint::Local(core) = endpoint.as_ref() else {
        anyhow::bail!("批量验收仅支持本地工作树");
    };
    let core = core.clone();
    tauri::async_runtime::spawn_blocking(move || match action {
        BatchAction::Read => core.verification_batch(),
        BatchAction::Start { nodes, parallel } => {
            core.run_verification_batch(nodes, parallel).map(Some)
        }
        BatchAction::Retry {
            run,
            revision,
            node,
        } => core
            .retry_verification_batch(&run, revision, node)
            .map(Some),
    })
    .await?
}

#[tauri::command]
async fn vela_verify(
    app: AppHandle,
    task: String,
    tier: String,
) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.verify(task, tier)).await
}

#[tauri::command]
async fn vela_evidence_index(
    app: AppHandle,
    task: String,
    run_id: String,
    step: u64,
) -> std::result::Result<Vec<EvidenceEntry>, String> {
    run(&app, move |endpoint| {
        endpoint.evidence_index(&task, &run_id, step)
    })
    .await
}

#[tauri::command]
async fn vela_evidence(
    app: AppHandle,
    task: String,
    run_id: String,
    step: u64,
    name: String,
) -> std::result::Result<String, String> {
    run(&app, move |endpoint| {
        endpoint.evidence(&task, &run_id, step, &name)
    })
    .await
}

#[tauri::command]
async fn vela_repair(
    app: AppHandle,
    task: String,
    run_id: String,
) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.repair(&task, &run_id)).await
}

#[tauri::command]
async fn vela_integration_preflight(
    app: AppHandle,
    task: String,
) -> std::result::Result<vela_core::IntegrationPreflight, String> {
    run(&app, move |endpoint| endpoint.integration_preflight(&task)).await
}

#[tauri::command]
async fn vela_review_action(
    app: AppHandle,
    task: String,
    action: String,
) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.review_action(&task, &action)).await
}

#[tauri::command]
async fn vela_today(app: AppHandle) -> std::result::Result<String, String> {
    run(&app, |endpoint| endpoint.today()).await
}

#[tauri::command]
async fn vela_memory_status(
    app: AppHandle,
    task: String,
    project: bool,
) -> std::result::Result<MemoryStatus, String> {
    run(&app, move |endpoint| endpoint.memory_status(&task, project)).await
}

#[tauri::command]
async fn vela_memory(
    app: AppHandle,
    task: String,
    project: bool,
) -> std::result::Result<String, String> {
    run(&app, move |endpoint| endpoint.memory(&task, project)).await
}

#[tauri::command]
async fn vela_memory_enabled(app: AppHandle, task: String) -> std::result::Result<bool, String> {
    run(&app, move |endpoint| endpoint.memory_enabled(&task)).await
}

#[tauri::command]
async fn vela_set_memory(
    app: AppHandle,
    task: String,
    enabled: bool,
) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.set_memory(&task, enabled)).await
}

#[tauri::command]
async fn vela_save_memory(
    app: AppHandle,
    task: String,
    project: bool,
    expected: String,
    content: String,
) -> std::result::Result<(), String> {
    run(&app, move |endpoint| {
        endpoint.save_memory(&task, project, &expected, &content)
    })
    .await
}

#[tauri::command]
async fn vela_memory_candidate(
    app: AppHandle,
    task: String,
    turn: String,
) -> std::result::Result<Option<String>, String> {
    run(&app, move |endpoint| {
        endpoint.memory_candidate(&task, &turn)
    })
    .await
}

#[tauri::command]
async fn vela_resolve_memory_candidate(
    app: AppHandle,
    task: String,
    turn: String,
    save: Option<MemorySave>,
) -> std::result::Result<(), String> {
    run(&app, move |endpoint| {
        endpoint.resolve_memory_candidate(&task, &turn, save)
    })
    .await
}

#[tauri::command]
async fn vela_skills(
    app: AppHandle,
    task: Option<String>,
) -> std::result::Result<Vec<SkillStatus>, String> {
    run(&app, move |endpoint| endpoint.skills(task.as_deref())).await
}

#[tauri::command]
async fn vela_preview_skill(
    app: AppHandle,
    name: String,
) -> std::result::Result<SkillPreview, String> {
    run(&app, move |endpoint| endpoint.preview_skill(&name)).await
}

#[tauri::command]
async fn vela_set_skill_enabled(
    app: AppHandle,
    task: Option<String>,
    name: String,
    enabled: Option<bool>,
) -> std::result::Result<(), String> {
    run(&app, move |endpoint| {
        endpoint.set_skill_enabled(task.as_deref(), &name, enabled)
    })
    .await
}

#[tauri::command]
async fn vela_trust_skill(
    app: AppHandle,
    task: String,
    name: String,
    digest: Option<String>,
) -> std::result::Result<(), String> {
    run(&app, move |endpoint| {
        endpoint.trust_skill(&task, &name, digest.as_deref())
    })
    .await
}

#[tauri::command]
async fn vela_generate_skill(app: AppHandle) -> std::result::Result<(), String> {
    run(&app, |endpoint| endpoint.generate_skill()).await
}

#[tauri::command]
async fn vela_skill_feedback(
    app: AppHandle,
    task: String,
    activation: i64,
    useful: bool,
) -> std::result::Result<(), String> {
    run(&app, move |endpoint| {
        endpoint.skill_feedback(&task, activation, useful)
    })
    .await
}

#[tauri::command]
async fn vela_preview_skill_install(
    app: AppHandle,
    task: String,
    name: String,
    target: String,
) -> std::result::Result<SkillInstallPreview, String> {
    run(&app, move |endpoint| {
        endpoint.preview_skill_install(&task, &name, &target)
    })
    .await
}

#[tauri::command]
async fn vela_install_skill(
    app: AppHandle,
    task: String,
    preview: SkillInstallPreview,
) -> std::result::Result<String, String> {
    run(&app, move |endpoint| endpoint.install_skill(&task, preview)).await
}

#[tauri::command]
async fn vela_add_engine(
    app: AppHandle,
    name: String,
    command: String,
    args: Vec<String>,
) -> std::result::Result<String, String> {
    run(&app, move |endpoint| {
        endpoint.add_engine(&name, Path::new(&command), &args)
    })
    .await
}

#[tauri::command]
async fn vela_probe_engine(app: AppHandle, id: String) -> std::result::Result<Engine, String> {
    run(&app, move |endpoint| endpoint.probe_engine(&id)).await
}

#[tauri::command]
async fn vela_remove_engine(app: AppHandle, id: String) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.remove_engine(&id)).await
}

#[tauri::command]
async fn vela_add_mcp_template(
    app: AppHandle,
    preset: String,
) -> std::result::Result<String, String> {
    run(&app, move |endpoint| endpoint.add_mcp_template(&preset)).await
}

#[tauri::command]
async fn vela_probe_mcp(app: AppHandle, id: String) -> std::result::Result<McpServer, String> {
    run(&app, move |endpoint| endpoint.probe_mcp(&id)).await
}

#[tauri::command]
async fn vela_remove_mcp(app: AppHandle, id: String) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.remove_mcp(&id)).await
}

#[tauri::command]
async fn vela_policies(app: AppHandle) -> std::result::Result<Vec<serde_json::Value>, String> {
    run(&app, |endpoint| endpoint.policies()).await
}

#[tauri::command]
async fn vela_set_policy(
    app: AppHandle,
    pattern: String,
    decision: String,
    reason: String,
) -> std::result::Result<String, String> {
    run(&app, move |endpoint| {
        endpoint.set_policy(&pattern, &decision, &reason)
    })
    .await
}

#[tauri::command]
async fn vela_remove_policy(app: AppHandle, id: String) -> std::result::Result<(), String> {
    run(&app, move |endpoint| endpoint.remove_policy(&id)).await
}

#[tauri::command]
async fn vela_doctor(app: AppHandle) -> std::result::Result<serde_json::Value, String> {
    let home = app.state::<AppState>().home.clone();
    tauri::async_runtime::spawn_blocking(move || Core::doctor_report(home))
        .await
        .map_err(|error| format!("后台任务失败：{error}"))?
        .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
async fn vela_connect_wsl(
    app: AppHandle,
    distro: String,
    install: bool,
) -> std::result::Result<(), String> {
    #[cfg(windows)]
    {
        let target = distro.clone();
        let endpoint = tauri::async_runtime::spawn_blocking(move || -> Result<Arc<Endpoint>> {
            if install {
                vela_core::bridge::install_core(&target)?;
            }
            let endpoint = Arc::new(vela_core::bridge::connect(&target)?);
            endpoint.tasks()?;
            endpoint.repositories()?;
            Ok(endpoint)
        })
        .await
        .map_err(|error| format!("后台任务失败：{error}"))?
        .map_err(|error| format!("{error:#}"))?;
        app.state::<AppState>().swap(distro, endpoint);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (app, distro, install);
        Err("当前平台不支持 WSL".into())
    }
}

#[tauri::command]
fn vela_use_local(app: AppHandle) -> std::result::Result<(), String> {
    let state = app.state::<AppState>();
    let endpoint = Arc::new(Endpoint::Local(state.local.clone()));
    state.swap(String::new(), endpoint);
    Ok(())
}

fn terminal_core(app: &AppHandle) -> std::result::Result<Arc<Core>, String> {
    #[cfg(windows)]
    {
        let endpoint = app.state::<AppState>().endpoint();
        endpoint
            .windows()
            .cloned()
            .map_err(|error| format!("{error:#}"))
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("当前平台不支持 Windows 终端".into())
    }
}

async fn terminal_call<T, F>(app: &AppHandle, f: F) -> std::result::Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(Arc<Core>) -> Result<T> + Send + 'static,
{
    let core = terminal_core(app)?;
    tauri::async_runtime::spawn_blocking(move || f(core))
        .await
        .map_err(|error| format!("后台任务失败：{error}"))?
        .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
async fn vela_terminal_open(
    app: AppHandle,
    task: String,
    rows: u16,
    cols: u16,
) -> std::result::Result<u32, String> {
    terminal_call(&app, move |core| core.terminal_open(&task, rows, cols)).await
}

#[tauri::command]
async fn vela_terminal_write(
    app: AppHandle,
    task: String,
    data: String,
) -> std::result::Result<(), String> {
    terminal_call(&app, move |core| {
        core.terminal_write(&task, data.as_bytes())
    })
    .await
}

#[tauri::command]
async fn vela_terminal_snapshot(
    app: AppHandle,
    task: String,
) -> std::result::Result<String, String> {
    terminal_call(&app, move |core| core.terminal_snapshot(&task)).await
}

#[tauri::command]
async fn vela_terminal_frame(
    app: AppHandle,
    task: String,
) -> std::result::Result<Option<vela_core::TerminalFrame>, String> {
    terminal_call(&app, move |core| core.terminal_frame(&task)).await
}

#[tauri::command]
async fn vela_terminal_close(
    app: AppHandle,
    task: String,
    reason: String,
) -> std::result::Result<bool, String> {
    terminal_call(&app, move |core| core.terminal_close(&task, &reason)).await
}

fn restore(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn setup_tray(app: &tauri::App) -> Result<()> {
    let show = MenuItem::with_id(app, "show", "打开 Vela", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 Vela", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    let icon = app
        .default_window_icon()
        .cloned()
        .context("缺少 Vela 图标")?;
    TrayIconBuilder::new()
        .icon(icon)
        .tooltip("Vela")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => restore(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                restore(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn setup_window(app: &tauri::App) -> Result<()> {
    let window = app.get_webview_window("main").context("缺少主窗口")?;
    let hide = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            let _ = hide.hide();
        }
    });
    Ok(())
}

fn setup_watcher(handle: AppHandle) {
    std::thread::spawn(move || {
        let mut last: Option<u64> = None;
        let mut failing = false;
        loop {
            std::thread::sleep(Duration::from_millis(250));
            match handle.state::<AppState>().endpoint().revision() {
                Ok(revision) => {
                    // 断连恢复后即使 revision 未变也发一次变更，
                    // 让界面刷新确认数据，而不是继续显示旧快照。
                    if failing || last != Some(revision) {
                        if failing {
                            eprintln!("vela watcher: revision 读取已恢复");
                        }
                        last = Some(revision);
                        let _ = handle.emit("vela://changed", revision);
                    }
                    failing = false;
                }
                Err(error) => {
                    // 只在进入失败状态时记录一次，不静默吞掉也不刷屏；
                    // 界面侧的 revision 轮询会据此判定断连并提示用户。
                    if !failing {
                        eprintln!("vela watcher: revision 读取失败：{error:#}");
                    }
                    failing = true;
                }
            }
        }
    });
}

fn cli() -> Option<i32> {
    if std::env::args().nth(1).as_deref() == Some("--model-fixture") {
        return Some(if vela_core::kernel::run_model_fixture().is_err() {
            1
        } else {
            0
        });
    }
    if std::env::args().any(|arg| arg == "--mock-agent") {
        if let Err(error) = vela_core::run_mock_agent() {
            eprintln!("{error}");
            return Some(1);
        }
        return Some(0);
    }
    if std::env::args().any(|arg| arg == "--acp-fixture") {
        if let Err(error) = vela_core::run_fixture() {
            eprintln!("{error}");
            return Some(1);
        }
        return Some(0);
    }
    if std::env::args().any(|arg| arg == "--mcp-fixture") {
        if let Err(error) = vela_core::run_mcp_fixture() {
            eprintln!("{error}");
            return Some(1);
        }
        return Some(0);
    }
    if std::env::args().any(|arg| arg == "--doctor-json") {
        match vela_core::home().and_then(Core::doctor_report) {
            Ok(report) => {
                println!("{report}");
                return Some(0);
            }
            Err(error) => {
                eprintln!("{error:#}");
                return Some(1);
            }
        }
    }
    if std::env::args().nth(1).as_deref() == Some("--wsl-doctor") {
        #[cfg(windows)]
        {
            let result = vela_core::bridge::distributions().and_then(|distros| {
                anyhow::ensure!(!distros.is_empty(), "未发现用户发行版");
                for distro in distros {
                    let status = vela_core::bridge::doctor(&distro)?;
                    println!("{distro}: {status}");
                }
                Ok(())
            });
            if let Err(error) = result {
                eprintln!("{error:#}");
                return Some(1);
            }
            return Some(0);
        }
        #[cfg(not(windows))]
        {
            eprintln!("当前平台不支持 WSL");
            return Some(1);
        }
    }
    if let Some(index) = std::env::args().position(|arg| arg == "--probe-engine") {
        let Some(id) = std::env::args().nth(index + 1) else {
            eprintln!("--probe-engine requires an id");
            return Some(1);
        };
        match vela_core::home().and_then(Core::open) {
            Ok(core) => match core.probe_engine(&id) {
                Ok(engine) => {
                    println!(
                        "{}",
                        serde_json::json!({"id":engine.id,"status":engine.status,"protocol":engine.protocol,"reason":engine.reason})
                    );
                    return Some(if engine.status == "verified" { 0 } else { 1 });
                }
                Err(error) => {
                    eprintln!("{error:#}");
                    return Some(1);
                }
            },
            Err(error) => {
                eprintln!("{error:#}");
                return Some(1);
            }
        }
    }
    None
}

fn main() {
    if let Some(code) = cli() {
        std::process::exit(code);
    }
    let home = match vela_core::home() {
        Ok(home) => home,
        Err(error) => {
            // GUI 子系统下没有控制台：写日志并弹原生对话框，不能只 eprintln。
            startup_error::report_startup_failure(&format!("{error:#}"), None);
            std::process::exit(1);
        }
    };
    let home_for_error = home.clone();
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            restore(app);
        }))
        .invoke_handler(tauri::generate_handler![
            vela_preview_task_graph,
            vela_preview_scheduler_recovery,
            vela_environment,
            vela_snapshot,
            vela_repositories,
            vela_tasks,
            vela_engines,
            vela_mcp_servers,
            vela_mcp_templates,
            vela_revision,
            vela_register,
            vela_preview,
            vela_trust,
            vela_local_branch_refs,
            vela_create_task,
            vela_prompt,
            vela_steer,
            vela_queue,
            vela_stop,
            vela_sleep,
            vela_wake,
            vela_archive,
            vela_pending_approval,
            vela_decide,
            vela_decide_builtin_chat,
            vela_events,
            vela_diff,
            github_checks::vela_github_pr_checks,
            vela_preview_commit,
            vela_commit,
            vela_checkpoint,
            vela_verify,
            vela_verification_batch,
            vela_evidence_index,
            vela_evidence,
            vela_repair,
            vela_integration_preflight,
            vela_review_action,
            vela_today,
            vela_memory_status,
            vela_memory,
            vela_memory_enabled,
            vela_set_memory,
            vela_save_memory,
            vela_memory_candidate,
            vela_resolve_memory_candidate,
            vela_skills,
            vela_preview_skill,
            vela_set_skill_enabled,
            vela_trust_skill,
            vela_generate_skill,
            vela_skill_feedback,
            vela_preview_skill_install,
            vela_install_skill,
            vela_add_engine,
            vela_probe_engine,
            vela_remove_engine,
            vela_add_mcp_template,
            vela_probe_mcp,
            vela_remove_mcp,
            vela_policies,
            vela_set_policy,
            vela_remove_policy,
            vela_doctor,
            vela_connect_wsl,
            vela_use_local,
            vela_terminal_open,
            vela_terminal_write,
            vela_terminal_snapshot,
            vela_terminal_frame,
            vela_terminal_close
        ])
        .setup(move |app| {
            let state =
                AppState::new(home).map_err(|error| std::io::Error::other(format!("{error:#}")))?;
            app.manage(state);
            setup_window(app)?;
            setup_tray(app)?;
            setup_watcher(app.handle().clone());
            Ok(())
        })
        .run(tauri::generate_context!());
    if let Err(error) = result {
        startup_error::report_startup_failure(
            &format!("{error:#}"),
            Some(home_for_error.as_path()),
        );
        std::process::exit(1);
    }
}

#[cfg(test)]
mod environment_slot_tests {
    use super::EnvironmentSlot;
    use std::sync::Arc;

    #[test]
    fn capture_keeps_name_endpoint_and_generation_from_one_swap() {
        let slot = EnvironmentSlot::new("local".into(), Arc::new(0_u64));
        let (name, endpoint, generation) = slot.capture();
        assert_eq!((name.as_str(), *endpoint, generation), ("local", 0, 0));

        slot.swap("Ubuntu".into(), Arc::new(1_u64));
        // 切换前捕获的快照仍是旧环境整体，不被新名字污染。
        assert_eq!((name.as_str(), *endpoint, generation), ("local", 0, 0));
        let (name, endpoint, generation) = slot.capture();
        assert_eq!((name.as_str(), *endpoint, generation), ("Ubuntu", 1, 1));

        slot.swap(String::new(), Arc::new(2_u64));
        let (name, endpoint, generation) = slot.capture();
        assert_eq!((name.as_str(), *endpoint, generation), ("", 2, 2));
    }

    #[test]
    fn concurrent_swaps_never_mix_name_and_endpoint() {
        // 名字编码 endpoint 值：任何一次捕获里两者不一致即为跨环境混合。
        let slot = Arc::new(EnvironmentSlot::new("env-0".into(), Arc::new(0_u64)));
        let writer = {
            let slot = slot.clone();
            std::thread::spawn(move || {
                for value in 1..=1000_u64 {
                    slot.swap(format!("env-{value}"), Arc::new(value));
                }
            })
        };
        let mut last_generation = 0;
        while !writer.is_finished() {
            let (name, endpoint, generation) = slot.capture();
            assert_eq!(name, format!("env-{endpoint}"));
            assert!(generation >= last_generation);
            last_generation = generation;
        }
        writer.join().unwrap();
        let (name, endpoint, generation) = slot.capture();
        assert_eq!(
            (name.as_str(), *endpoint, generation),
            ("env-1000", 1000, 1000)
        );
    }
}
