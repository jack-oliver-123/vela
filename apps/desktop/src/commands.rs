use super::{github_checks, AppState};
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::{borrow::Borrow, path::PathBuf, sync::Arc};
use tauri::{AppHandle, Manager};
use vela_core::provider::{
    ModelSelection, Provider, ProviderInput, ProviderSecret, ProviderTestResult,
};
use vela_core::{
    bridge::Endpoint, Bot, BotTask, Engine, McpServer, McpTemplate, Repository, Task, TaskActivity,
};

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
    bots: Vec<Bot>,
    bot_tasks: Vec<BotTask>,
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
            activities: endpoint.activities().unwrap_or_else(|error| {
                eprintln!("任务日志读取失败，暂用任务状态：{error:#}");
                Vec::new()
            }),
            engines: endpoint.engines()?,
            mcp_servers: endpoint.mcp_servers()?,
            mcp_templates: endpoint.mcp_templates()?,
            bots: endpoint.bots()?,
            bot_tasks: endpoint.bot_tasks()?,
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
            #[allow(unused_imports)]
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
                vela_sync_providers,
                vela_providers,
                vela_save_provider,
                vela_delete_provider,
                vela_set_provider_api_key,
                vela_create_preset_provider,
                vela_test_provider,
                vela_default_model,
                vela_set_default_model,
                vela_task_model,
                vela_set_task_model,
                vela_task_reasoning_effort,
                vela_set_task_reasoning_effort,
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

/// Provider 配置与密钥只归宿主 Core：切到 WSL 后仍由 Windows 侧的 SQLite
/// 与系统凭据库持有，再单向推送快照给 WSL 内核。
async fn run_local<T, F>(app: &AppHandle, f: F) -> std::result::Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(Arc<vela_core::Core>) -> Result<T> + Send + 'static,
{
    let core = app.state::<AppState>().local.clone();
    tauri::async_runtime::spawn_blocking(move || f(core))
        .await
        .map_err(|error| format!("后台任务失败：{error}"))?
        .map_err(|error| format!("{error:#}"))
}

fn push_providers_to(endpoint: &Endpoint, local: &vela_core::Core) -> Result<()> {
    if !endpoint.is_wsl() {
        // 非 WSL 时不清除待重试标记：WSL 缓存仍是旧快照，
        // 切回 WSL 后列提供商时会重试推送（issue #470）。
        return Ok(());
    }
    let result = (|| -> Result<()> {
        let providers = local.providers()?;
        let mut secrets = Vec::with_capacity(providers.len());
        for provider in &providers {
            secrets.push(ProviderSecret {
                provider_id: provider.id.clone(),
                api_key: local.provider_api_key(&provider.id)?,
            });
        }
        endpoint.sync_providers_from_host(providers, secrets, local.default_model()?)
    })();
    match result {
        Ok(()) => {
            local.set_provider_sync_pending(false)?;
            Ok(())
        }
        Err(error) => {
            // 登记待重试，避免 WSL 缓存长期持有已撤销的旧密钥（issue #470）。
            if let Err(mark_error) = local.set_provider_sync_pending(true) {
                return Err(error).context(format!(
                    "推送提供商快照失败，且登记待重试也失败：{mark_error:#}"
                ));
            }
            Err(error).context("推送提供商快照到 WSL 失败，已登记待重试")
        }
    }
}

/// 撤销类操作（删除/清空密钥）即使本地部分失败也必须推送快照：
/// 本地 DB 已落撤销时，WSL 侧要同步去掉 provider/旧密钥（issue #470）。
fn revoke_then_push(
    endpoint: &Endpoint,
    local: &vela_core::Core,
    local_result: Result<()>,
) -> Result<()> {
    let push_result = push_providers_to(endpoint, local);
    match (local_result, push_result) {
        (Ok(()), push) => push,
        (Err(local_error), Ok(())) => Err(local_error),
        (Err(local_error), Err(push_error)) => Err(local_error).context(format!(
            "本地撤销未完全成功，且推送 WSL 快照也失败（已登记待重试）：{push_error:#}"
        )),
    }
}

#[tauri::command]
async fn vela_providers(app: AppHandle) -> std::result::Result<Vec<Provider>, String> {
    let endpoint = app.state::<AppState>().endpoint();
    let local = app.state::<AppState>().local.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Vec<Provider>> {
        // 上次推送失败时借列表机会重试（issue #470）；仍失败则保留
        // 待重试标记且不阻断列表，首次失败已向用户报错。
        if endpoint.is_wsl() && local.provider_sync_pending().unwrap_or(false) {
            let _ = push_providers_to(&endpoint, &local);
        }
        local.providers()
    })
    .await
    .map_err(|error| format!("后台任务失败：{error}"))?
    .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
async fn vela_save_provider(
    app: AppHandle,
    input: ProviderInput,
) -> std::result::Result<Provider, String> {
    let endpoint = app.state::<AppState>().endpoint();
    let local = app.state::<AppState>().local.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Provider> {
        let provider = local.save_provider(input)?;
        push_providers_to(&endpoint, &local)?;
        Ok(provider)
    })
    .await
    .map_err(|error| format!("后台任务失败：{error}"))?
    .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
async fn vela_delete_provider(app: AppHandle, id: String) -> std::result::Result<(), String> {
    let endpoint = app.state::<AppState>().endpoint();
    let local = app.state::<AppState>().local.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<()> {
        let local_result = local.delete_provider(&id);
        revoke_then_push(&endpoint, &local, local_result)
    })
    .await
    .map_err(|error| format!("后台任务失败：{error}"))?
    .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
async fn vela_set_provider_api_key(
    app: AppHandle,
    id: String,
    api_key: String,
) -> std::result::Result<(), String> {
    let endpoint = app.state::<AppState>().endpoint();
    let local = app.state::<AppState>().local.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<()> {
        let local_result = local.set_provider_api_key(&id, &api_key);
        revoke_then_push(&endpoint, &local, local_result)
    })
    .await
    .map_err(|error| format!("后台任务失败：{error}"))?
    .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
async fn vela_create_preset_provider(
    app: AppHandle,
    preset_id: String,
    api_key: Option<String>,
) -> std::result::Result<Provider, String> {
    let endpoint = app.state::<AppState>().endpoint();
    let local = app.state::<AppState>().local.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Provider> {
        let provider = local.create_preset_provider(&preset_id, api_key)?;
        push_providers_to(&endpoint, &local)?;
        Ok(provider)
    })
    .await
    .map_err(|error| format!("后台任务失败：{error}"))?
    .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
async fn vela_test_provider(
    app: AppHandle,
    id: String,
) -> std::result::Result<ProviderTestResult, String> {
    run_local(&app, move |core| core.test_provider(&id)).await
}

#[tauri::command]
async fn vela_default_model(app: AppHandle) -> std::result::Result<Option<ModelSelection>, String> {
    run_local(&app, |core| core.default_model()).await
}

#[tauri::command]
async fn vela_set_default_model(
    app: AppHandle,
    selection: ModelSelection,
) -> std::result::Result<(), String> {
    let endpoint = app.state::<AppState>().endpoint();
    let local = app.state::<AppState>().local.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<()> {
        local.set_default_model(selection)?;
        push_providers_to(&endpoint, &local)
    })
    .await
    .map_err(|error| format!("后台任务失败：{error}"))?
    .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
async fn vela_task_model(
    app: AppHandle,
    task: String,
) -> std::result::Result<Option<ModelSelection>, String> {
    let endpoint = app.state::<AppState>().endpoint();
    let local = app.state::<AppState>().local.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Option<ModelSelection>> {
        if endpoint.is_wsl() {
            return match endpoint.task_model(&task)? {
                Some(selection) => Ok(Some(selection)),
                None => local.default_model(),
            };
        }
        endpoint.task_model(&task)
    })
    .await
    .map_err(|error| format!("后台任务失败：{error}"))?
    .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
async fn vela_set_task_model(
    app: AppHandle,
    task: String,
    selection: ModelSelection,
) -> std::result::Result<(), String> {
    let endpoint = app.state::<AppState>().endpoint();
    let local = app.state::<AppState>().local.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<()> {
        push_providers_to(&endpoint, &local)?;
        endpoint.set_task_model(&task, selection)
    })
    .await
    .map_err(|error| format!("后台任务失败：{error}"))?
    .map_err(|error| format!("{error:#}"))
}

#[tauri::command]
async fn vela_task_reasoning_effort(
    app: AppHandle,
    task: String,
) -> std::result::Result<Option<String>, String> {
    run(&app, move |endpoint| endpoint.task_reasoning_effort(&task)).await
}

#[tauri::command]
async fn vela_set_task_reasoning_effort(
    app: AppHandle,
    task: String,
    effort: Option<String>,
) -> std::result::Result<(), String> {
    run(&app, move |endpoint| {
        endpoint.set_task_reasoning_effort(&task, effort.as_deref())
    })
    .await
}

#[tauri::command]
async fn vela_sync_providers(app: AppHandle) -> std::result::Result<(), String> {
    let endpoint = app.state::<AppState>().endpoint();
    let local = app.state::<AppState>().local.clone();
    tauri::async_runtime::spawn_blocking(move || push_providers_to(&endpoint, &local))
        .await
        .map_err(|error| format!("后台任务失败：{error}"))?
        .map_err(|error| format!("{error:#}"))
}
