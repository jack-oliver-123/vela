use super::{github_checks, AppState};
use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use std::{borrow::Borrow, path::PathBuf, sync::Arc};
use tauri::{AppHandle, Manager};
use vela_core::{bridge::Endpoint, Engine, McpServer, McpTemplate, Repository, Task, TaskActivity};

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
    channel: String,
}

/// 单次刷新快照：环境信息与全部列表来自同一次原子捕获的 endpoint，
/// 切换发生在查询期间时整份快照仍属于捕获时的环境（issue #93）。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    environment: EnvironmentInfo,
    repositories: Vec<Repository>,
    tasks: Vec<Task>,
    activities: Vec<TaskActivity>,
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
        mcp_error: state.mcp_error(),
        version: vela_core::VERSION.into(),
        channel: vela_core::BUILD_CHANNEL.into(),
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
            activities: endpoint.activities()?,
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
async fn vela_doctor(app: AppHandle) -> std::result::Result<serde_json::Value, String> {
    // 体检走当前 endpoint（issue #152）：切到 WSL 后查 WSL core 的
    // home，不再固定查 Windows 本地 home。名字、endpoint 与代次原子
    // 捕获并标注进报告，体检期间切换也不会把结果冒充新环境。
    let (name, endpoint, generation) = app.state::<AppState>().environment.capture();
    tauri::async_runtime::spawn_blocking(move || -> Result<serde_json::Value> {
        let mut report = endpoint.doctor()?;
        if let Some(object) = report.as_object_mut() {
            object.insert("environment".into(), name.into());
            object.insert("generation".into(), generation.into());
        }
        Ok(report)
    })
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

// Operations without a frontend name remain available to other Endpoint callers.
macro_rules! command {
    ([] $($rest:tt)*) => {};
    ([$name:ident] $method:ident ($($arg:ident: $input:ty => $owned:ty $(; $convert:ident)?),*) -> $output:ty) => {
        #[tauri::command]
        pub(super) async fn $name(app: AppHandle, $($arg: $owned),*) -> std::result::Result<$output, String> {
            run(&app, move |endpoint| endpoint.$method($($arg $(.$convert())?),*)).await
        }
    };
}

macro_rules! desktop_operations {
    (remote { $($domain:ident {
        $([$($cmd:ident)?] $method:ident $args:tt -> $output:ty $(, $option:ident $value:tt)*;)*
    })* }
    local { $($group:ident ($reason:literal $(, $platform:meta, $unsupported:literal)?) {
        $([$command:ident] $local:ident $params:tt -> $result:ty;)*
    })* }) => {
        $(mod $domain {
            use super::*;
            $(command!([$($cmd)?] $method $args -> $output);)*
        })*
        $(
            $(#[cfg($platform)])?
            mod $group {
                use super::*;
                $(command!([$command] $local $params -> $result);)*
            }

            #[cfg(not(all($($platform)?)))]
            mod $group {
                const REASON: &str = concat!($($unsupported)?);
                $(
                    #[tauri::command]
                    pub(super) async fn $command() -> std::result::Result<(), String> {
                        Err(REASON.into())
                    }
                )*
            }
        )*

        pub(super) fn handler() -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
            tauri::generate_handler![
                vela_preview_task_graph,
                vela_preview_scheduler_recovery,
                vela_environment,
                vela_snapshot,
                vela_create_task,
                github_checks::vela_github_pr_checks,
                vela_doctor,
                vela_connect_wsl,
                vela_use_local,
                $($($($domain::$cmd,)?)*)*
                $($($group::$command,)*)*
            ]
        }
    };
}

vela_core::operation_catalog!(desktop_operations);
