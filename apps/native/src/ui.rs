mod chrome;
mod components;
mod focus;
mod overlays;
mod workspace;

use crate::desktop::{Action as DesktopAction, Desktop};
#[cfg(test)]
use components::verify_summary;
use components::{sleep_button, verify_text};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, InputState, TextareaState},
    text::{MarkdownNode, TextView, TextViewStyle},
    v_flex, Icon, Sizable as _, Theme, ThemeMode,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::StyleRefinement;
use gpui_kit::*;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};
use vela_core::bridge::{self, Endpoint};
use vela_core::{Approval, Core, Engine, Event, EvidenceEntry, McpServer, Repository, Task};

use crate::theme::{
    font, motion, radius, rgb, space, CANVAS, DARK, HAIRLINE, INK, MUTED, REDUCE_MOTION,
    RED_BORDER, RED_SOFT, RED_TEXT, SECONDARY, SIDEBAR, SUBTLE, TITLEBAR, WINDOW_ACTIVE,
};

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Vela,
    Agents,
    Focus,
}

#[derive(Clone)]
struct Row {
    kind: RowKind,
}

#[derive(Clone)]
enum RowKind {
    User(String),
    Pending {
        id: String,
        label: String,
    },
    Agent(String),
    System(String),
    Tool {
        call: String,
        label: String,
        status: String,
    },
    Verify {
        key: String,
        run: String,
        tier: String,
        step: u64,
        files: Vec<String>,
        exit: Option<i64>,
        name: String,
        status: String,
        duration: u64,
        log: String,
        hook: bool,
        optional: bool,
    },
}

fn visible_verify_run<'a>(rows: &'a [Row], selected: Option<&str>) -> Option<&'a str> {
    let mut runs = rows.iter().filter_map(|row| match &row.kind {
        RowKind::Verify { run, .. } => Some(run.as_str()),
        _ => None,
    });
    selected
        .and_then(|selected| runs.clone().find(|run| *run == selected))
        .or_else(|| runs.next_back())
}

fn load_visible_evidence<T>(
    rows: &[Row],
    selected: Option<&str>,
    mut fetch: impl FnMut(&str, u64) -> anyhow::Result<Vec<T>>,
) -> Vec<(String, anyhow::Result<Vec<T>>)> {
    let Some(visible) = visible_verify_run(rows, selected) else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| match &row.kind {
            RowKind::Verify {
                run, step, files, ..
            } if run == visible => {
                let entries = if files.is_empty() {
                    Ok(Vec::new())
                } else {
                    fetch(visible, *step)
                };
                Some((format!("{visible}:{step}"), entries))
            }
            _ => None,
        })
        .collect()
}

#[derive(Clone)]
struct Comment {
    path: String,
    line: u32,
    text: String,
}

#[derive(Clone)]
struct DiffLine {
    text: String,
    kind: char,
    old: Option<u32>,
    new: Option<u32>,
    path: String,
}

#[derive(Default)]
struct Transcript {
    cursor: i64,
    diff_seq: i64,
    approval: Option<Approval>,
    rows: Vec<Row>,
    pending_interrupt_reason: Option<String>,
    pending_manual_compact_turn: Option<String>,
}

#[derive(Default)]
struct TaskProjection {
    transcripts: HashMap<String, Transcript>,
    approvals: Vec<Approval>,
    initialized: bool,
    last_revision: u64,
    retry: Option<SyncRetry>,
}

struct SyncRetry {
    due: Instant,
    delay: Duration,
    error: String,
}

impl TaskProjection {
    fn due(&self, revision: u64, now: Instant) -> bool {
        match &self.retry {
            Some(retry) => now >= retry.due,
            None => revision != self.last_revision,
        }
    }

    fn finish(&mut self, revision: u64, now: Instant, result: &anyhow::Result<()>) {
        if let Err(error) = result {
            let delay = self
                .retry
                .as_ref()
                .map_or(Duration::from_millis(250), |retry| {
                    (retry.delay * 2).min(Duration::from_secs(4))
                });
            self.retry = Some(SyncRetry {
                due: now + delay,
                delay,
                error: format!("工作区同步失败，正在重试：{error:#}"),
            });
        } else {
            self.last_revision = revision;
            self.retry = None;
        }
    }

    fn refresh<'a>(
        &mut self,
        tasks: impl IntoIterator<Item = (&'a str, bool)>,
        selected: Option<&str>,
        mut read: impl FnMut(&str, i64) -> anyhow::Result<Vec<Event>>,
    ) -> anyhow::Result<bool> {
        let mut batches = Vec::new();
        for (task, sleeping) in tasks {
            if sleeping && Some(task) != selected {
                continue;
            }
            let cursor = self.transcripts.get(task).map_or(0, |item| item.cursor);
            batches.push((task, read(task, cursor)?));
        }
        let mut approvals = Vec::new();
        for (task, events) in batches {
            let transcript = self.transcripts.entry(task.to_owned()).or_default();
            transcript.apply(task, &events);
            if let Some(approval) = &transcript.approval {
                approvals.push(approval.clone());
            }
        }
        let added = self.initialized && has_new_request(&self.approvals, &approvals);
        self.approvals = approvals;
        self.initialized = true;
        Ok(added)
    }
}

struct Draft {
    evidence: Option<Preview>,
    filter: Entity<InputState>,
    html: Option<tempfile::NamedTempFile>,
    prompt: Entity<TextareaState>,
    comment: Entity<InputState>,
    terminal: Entity<InputState>,
    commit_message: Entity<InputState>,
    commit_preview: Option<(vela_core::workspace::CommitPreview, Arc<[DiffLine]>)>,
    comments: Vec<Comment>,
    selected_line: Option<(String, u32)>,
}

enum Preview {
    Text(String),
    Markdown(String),
    Picture(Arc<Image>),
}

/// Markdown 证据用 GPUI 原生富文本渲染；`mermaid` 围栏先显示源码，接管点留给 v0.1.1019。
fn markdown_view(text: &str) -> TextView {
    let mut table = StyleRefinement::default();
    table.overflow.x = Some(gpui_kit::Overflow::Scroll);
    let mut table_cell = StyleRefinement::default();
    table_cell.text.white_space = Some(gpui_kit::WhiteSpace::Nowrap);
    TextView::markdown("evidence-markdown", text.to_owned())
        .style(TextViewStyle::default().table(table).table_cell(table_cell))
        .markdown_block_parser(|node, cx| {
            let markdown::mdast::Node::Code(code) = node else {
                return None;
            };
            if code.lang.as_deref() != Some("mermaid") {
                return None;
            }
            Some(
                MarkdownNode::new("mermaid-unrendered", ())
                    .text(code.value.clone())
                    .markdown(cx.node_source(node).unwrap_or_default())
                    .accessibility_label("Mermaid 未渲染"),
            )
        })
        .markdown_block_renderer("mermaid-unrendered", |node, _, _| {
            div()
                .rounded(px(6.))
                .bg(rgb(SUBTLE))
                .p(px(space::S8))
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(MUTED))
                        .child("Mermaid 未渲染 · v0.1.1019 接管"),
                )
                .child(
                    div()
                        .font_family("Cascadia Code")
                        .text_size(px(10.5))
                        .child(node.as_text().to_owned()),
                )
        })
}

/// 一步验收的展示数据。只拼 `verify.result` 事件里真实存在的字段，不推测无数据源的计数。
#[derive(Clone)]
struct VerifyStep {
    run: String,
    tier: String,
    step: u64,
    name: String,
    status: String,
    duration: u64,
    log: String,
    files: Vec<String>,
    exit: Option<i64>,
    hook: bool,
    optional: bool,
}

impl Draft {
    fn new(window: &mut Window, cx: &mut Context<VelaApp>) -> Self {
        Self {
            evidence: None,
            filter: cx.new(|cx| InputState::new(window, cx).placeholder("按文件名过滤证据")),
            html: None,
            prompt: cx.new(|cx| {
                TextareaState::new(window, cx).placeholder("随便问 — @ 引用文件，/ 使用命令")
            }),
            comment: cx.new(|cx| InputState::new(window, cx).placeholder("对这个改动说明意见")),
            commit_message: cx.new(|cx| InputState::new(window, cx).placeholder("提交说明")),
            commit_preview: None,
            terminal: cx.new(|cx| InputState::new(window, cx).placeholder("输入命令，Enter 发送")),
            comments: Vec::new(),
            selected_line: None,
        }
    }
}

struct Environment {
    core: Arc<Endpoint>,
    draft: Draft,
    drafts: HashMap<String, Draft>,
    selected: Option<String>,
    repo: Option<String>,
}

struct MemoryEditor {
    task: String,
    project: bool,
    enabled: bool,
    original: String,
    input: Entity<TextareaState>,
}

pub struct VelaApp {
    core: Arc<Endpoint>,
    mcp_pipe: Option<vela_core::mcp_pipe::Server>,
    environment: String,
    environments: HashMap<String, Environment>,
    distros: Vec<String>,
    connecting: bool,
    missing_core: Option<String>,
    templates: Vec<vela_core::McpTemplate>,
    desktop: Option<Desktop>,
    show_commands: bool,
    today: Option<String>,
    memory: Option<MemoryEditor>,
    screen: Screen,
    repos: Vec<Repository>,
    tasks: Vec<Task>,
    selected_repo: Option<String>,
    engines: Vec<Engine>,
    mcps: Vec<McpServer>,
    selected_engine: String,
    selected_task: Option<String>,
    projection: TaskProjection,
    diff_lines: Arc<[DiffLine]>,
    diff_seq: i64,
    evidence_index: HashMap<String, Vec<EvidenceEntry>>,
    evidence_errors: HashMap<String, String>,
    thumbs: HashMap<String, Arc<Image>>,
    evidence_pick: Option<(String, u64, usize)>,
    evidence_focus: HashMap<String, FocusHandle>,
    selected_run: Option<String>,
    show_runs: bool,
    right_tab: usize,
    draft: Draft,
    saved_drafts: HashMap<String, Draft>,
    title: Entity<InputState>,
    path: Entity<InputState>,
    engine_name: Entity<InputState>,
    engine_command: Entity<InputState>,
    engine_args: Entity<InputState>,
    show_new_task: bool,
    show_repo: bool,
    sidebar_collapsed: bool,
    pub(super) sidebar_anim_gen: u64,
    pub(super) screen_anim_gen: u64,
    pub(super) tab_anim_gen: u64,
    pub(super) overlay_anim_gen: u64,
    pub(super) overlay_focus: FocusHandle,
    pub(super) expanded_tools: HashSet<String>,
    motion_initialized: bool,
    prev_sidebar_visible: bool,
    prev_surface_key: (Screen, bool),
    prev_right_tab: usize,
    prev_overlay_tag: u8,
    error: String,
    trust_hash: String,
    trusted: bool,
    terminal_text: String,
    terminal_subscription: Option<Subscription>,
}

impl VelaApp {
    pub fn new(core: Arc<Core>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        WINDOW_ACTIVE.set(window.is_window_active());
        REDUCE_MOTION.set(cx.reduce_motion());
        let draft = Draft::new(window, cx);
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("任务标题"));
        let path = cx.new(|cx| InputState::new(window, cx).placeholder("C:\\Code\\project"));
        let engine_name = cx.new(|cx| InputState::new(window, cx).placeholder("引擎名称"));
        let engine_command =
            cx.new(|cx| InputState::new(window, cx).placeholder("C:\\Tools\\adapter.exe"));
        let engine_args = cx.new(|cx| InputState::new(window, cx).placeholder("参数，空格分隔"));
        let (desktop, error) = if cfg!(test) {
            (None, String::new())
        } else {
            match Desktop::install(window, cx) {
                Ok(desktop) => {
                    let warning = desktop.warning();
                    (Some(desktop), warning)
                }
                Err(error) => (None, format!("系统托盘不可用，关闭窗口将退出：{error:#}")),
            }
        };
        let core = Arc::new(Endpoint::Local(core));
        let mut error = error;
        let mcp_pipe = if cfg!(test) {
            None
        } else {
            match vela_core::home()
                .and_then(|home| vela_core::mcp_pipe::Server::start(&home, core.clone()))
            {
                Ok(server) => Some(server),
                Err(failure) => {
                    error.push_str(&format!("MCP 写入通道不可用：{failure:#}"));
                    None
                }
            }
        };
        let mut this = Self {
            core,
            mcp_pipe,
            environment: String::new(),
            environments: HashMap::new(),
            distros: Vec::new(),
            connecting: false,
            missing_core: None,
            templates: vec![],
            desktop,
            show_commands: false,
            today: None,
            memory: None,
            screen: Screen::Vela,
            repos: vec![],
            tasks: vec![],
            selected_repo: None,
            engines: vec![],
            mcps: vec![],
            selected_engine: vela_core::kernel::ENGINE_ID.into(),
            selected_task: None,
            projection: TaskProjection::default(),
            diff_lines: Arc::default(),
            diff_seq: -1,
            evidence_index: HashMap::new(),
            evidence_errors: HashMap::new(),
            thumbs: HashMap::new(),
            evidence_pick: None,
            evidence_focus: HashMap::new(),
            selected_run: None,
            show_runs: false,
            right_tab: 0,
            draft,
            saved_drafts: HashMap::new(),
            title,
            path,
            engine_name,
            engine_command,
            engine_args,
            show_new_task: false,
            show_repo: false,
            sidebar_collapsed: false,
            sidebar_anim_gen: 0,
            screen_anim_gen: 0,
            tab_anim_gen: 0,
            overlay_anim_gen: 0,
            overlay_focus: cx.focus_handle(),
            expanded_tools: HashSet::new(),
            motion_initialized: false,
            prev_sidebar_visible: true,
            prev_surface_key: (Screen::Vela, false),
            prev_right_tab: 0,
            prev_overlay_tag: 0,
            error,
            trust_hash: String::new(),
            trusted: false,
            terminal_text: String::new(),
            terminal_subscription: None,
        };
        cx.observe_window_activation(window, |_, window, cx| {
            WINDOW_ACTIVE.set(window.is_window_active());
            cx.notify();
        })
        .detach();
        this.subscribe_terminal(window, cx);
        cx.subscribe_in(
            &this.draft.filter,
            window,
            |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        )
        .detach();
        this.reload(cx);
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                break;
            }
        })
        .detach();
        this
    }

    fn environment_name(&self) -> String {
        if self.environment.is_empty() {
            "Windows 本地".into()
        } else {
            format!("WSL · {}", self.environment)
        }
    }

    fn theme(&mut self, cx: &mut Context<Self>) {
        DARK.set(!DARK.get());
        Theme::change(
            if DARK.get() {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            None,
            cx,
        );
        Theme::update(cx, |theme| {
            theme.background = rgb(CANVAS).into();
            theme.foreground = rgb(INK).into();
            theme.border = rgb(HAIRLINE).into();
            theme.input = rgb(HAIRLINE).into();
            theme.muted = rgb(SIDEBAR).into();
            theme.muted_foreground = rgb(SECONDARY).into();
            theme.title_bar = rgb(TITLEBAR).into();
            theme.title_bar_border = rgb(HAIRLINE).into();
        });
        cx.notify();
    }

    fn open_today(&mut self, cx: &mut Context<Self>) {
        match self.core.today() {
            Ok(report) => {
                self.show_commands = true;
                self.today = Some(report);
            }
            Err(error) => self.error = error.to_string(),
        }
        cx.notify();
    }

    fn edit_memory(&mut self, project: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.task() else {
            return;
        };
        let result = (|| {
            let original = self.core.memory(&task.id, project)?;
            let enabled = self.core.memory_enabled(&task.id)?;
            let input = cx.new(|cx| TextareaState::new(window, cx));
            input.update(cx, |state, cx| {
                state.set_value(original.clone(), window, cx)
            });
            anyhow::Ok(MemoryEditor {
                task: task.id,
                project,
                original,
                input,
                enabled,
            })
        })();
        match result {
            Ok(editor) => self.memory = Some(editor),
            Err(error) => self.error = error.to_string(),
        }
        cx.notify();
    }

    fn list_distros(&mut self, cx: &mut Context<Self>) {
        let scan = cx
            .background_executor()
            .spawn(async { bridge::distributions() });
        cx.spawn(async move |this, cx| {
            let result = scan.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(names) if !names.is_empty() => this.distros = names,
                    Ok(_) => this.error = "未找到用户 WSL 发行版".into(),
                    Err(error) => this.error = format!("{error:#}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn switch(&mut self, name: String, install: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.connecting || (self.environment == name && !self.core.disconnected()) {
            return;
        }
        self.connecting = true;
        self.missing_core = None;
        let saved = self.environments.get(&name).map(|env| env.core.clone());
        let target = name.clone();
        let connect = cx.background_executor().spawn(async move {
            if install {
                bridge::install_core(&target)?;
            }
            let core = match saved {
                Some(core) if core.revision().is_ok() => core,
                _ => Arc::new(bridge::connect(&target)?),
            };
            core.tasks()?;
            core.repositories()?;
            anyhow::Ok(core)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = connect.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.connecting = false;
                this.show_commands = false;
                this.today = None;
                this.memory = None;
                let core = match result {
                    Ok(core) => core,
                    Err(error) => {
                        if error.is::<bridge::MissingCore>() {
                            this.missing_core = Some(name.clone());
                        }
                        this.error =
                            format!("切换失败，仍在 {}：{error:#}", this.environment_name());
                        cx.notify();
                        return;
                    }
                };
                if let Some(pipe) = &this.mcp_pipe {
                    pipe.switch(core.clone());
                }
                if name == this.environment {
                    this.core = core;
                    this.error.clear();
                    this.projection = TaskProjection::default();
                    this.diff_seq = -1;
                    this.reload(cx);
                    cx.notify();
                    return;
                }
                let next = this
                    .environments
                    .remove(&name)
                    .unwrap_or_else(|| Environment {
                        core: core.clone(),
                        draft: Draft::new(window, cx),
                        drafts: HashMap::new(),
                        selected: None,
                        repo: None,
                    });
                this.environments.insert(
                    std::mem::replace(&mut this.environment, name),
                    Environment {
                        core: std::mem::replace(&mut this.core, core),
                        draft: std::mem::replace(&mut this.draft, next.draft),
                        drafts: std::mem::replace(&mut this.saved_drafts, next.drafts),
                        selected: std::mem::replace(&mut this.selected_task, next.selected),
                        repo: std::mem::replace(&mut this.selected_repo, next.repo),
                    },
                );
                this.projection = TaskProjection::default();
                this.tasks.clear();
                this.repos.clear();
                this.engines.clear();
                this.mcps.clear();
                this.templates.clear();
                this.error.clear();
                this.trusted = false;
                this.trust_hash.clear();
                this.selected_engine = vela_core::kernel::ENGINE_ID.into();
                this.screen = Screen::Vela;
                this.right_tab = 0;
                this.diff_lines = Arc::default();
                this.diff_seq = -1;
                this.terminal_text.clear();
                this.show_new_task = false;
                this.show_repo = false;
                this.expanded_tools.clear();
                for input in [&this.title, &this.engine_args, &this.engine_name] {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
                let local = this.environment.is_empty();
                this.path = cx.new(|cx| {
                    InputState::new(window, cx).placeholder(if local {
                        r"C:\Code\project"
                    } else {
                        "/home/user/project"
                    })
                });
                this.engine_command = cx.new(|cx| {
                    InputState::new(window, cx).placeholder(if local {
                        r"C:\Tools\adapter.exe"
                    } else {
                        "/usr/bin/adapter"
                    })
                });
                this.subscribe_terminal(window, cx);
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        if let Some(desktop) = &mut self.desktop {
            for action in desktop.actions() {
                self.command(action, cx);
            }
        }
        if self.projection.retry.is_some() && !self.projection.due(0, Instant::now()) {
            return;
        }
        if self.core.revision().map_or(true, |revision| {
            self.projection.due(revision, Instant::now())
        }) {
            self.reload(cx);
            cx.notify();
        }
        if let Some(task) = self.task() {
            if task.terminal_open {
                match self
                    .core
                    .windows()
                    .and_then(|core| core.terminal_snapshot(&task.id))
                {
                    Ok(text) if text != self.terminal_text => {
                        self.terminal_text = text;
                        cx.notify();
                    }
                    Ok(_) => {}
                    Err(error) => self.error = error.to_string(),
                }
            }
        }
    }

    fn command(&mut self, action: DesktopAction, cx: &mut Context<Self>) {
        if action == DesktopAction::Theme {
            self.theme(cx);
            return;
        }
        if self.memory.is_some() && self.show_commands && action != DesktopAction::Quit {
            return;
        }
        self.show_commands = false;
        match action {
            DesktopAction::Quit => {
                self.desktop.take();
                cx.quit();
                return;
            }
            DesktopAction::Restore => {}
            DesktopAction::Today if !self.show_new_task && !self.show_repo => self.open_today(cx),
            DesktopAction::Today | DesktopAction::Theme => {}
            DesktopAction::Palette => {
                if !self.show_new_task && !self.show_repo {
                    self.today = None;
                    self.memory = None;
                    self.show_commands = true;
                }
            }
            DesktopAction::Sidebar => {
                if self.screen == Screen::Focus {
                    self.screen = Screen::Vela;
                    self.sidebar_collapsed = false;
                } else {
                    self.sidebar_collapsed = !self.sidebar_collapsed;
                }
            }
            DesktopAction::Review => {
                if self.screen == Screen::Focus {
                    self.screen = Screen::Vela;
                } else if self.task().is_some() {
                    self.screen = Screen::Focus;
                    self.diff_seq = -1;
                } else {
                    self.error = "请先选择需要审查的任务。".into();
                }
            }
        }
        self.reload(cx);
        cx.notify();
    }

    fn task(&self) -> Option<Task> {
        self.selected_task
            .as_ref()
            .and_then(|id| self.tasks.iter().find(|task| &task.id == id).cloned())
    }

    fn rows(&self) -> &[Row] {
        self.selected_task
            .as_ref()
            .and_then(|id| self.projection.transcripts.get(id))
            .map_or(&[], |transcript| transcript.rows.as_slice())
    }
    fn repo(&self, id: &str) -> Option<Repository> {
        self.repos.iter().find(|repo| repo.id == id).cloned()
    }

    fn reload(&mut self, _cx: &mut Context<Self>) {
        let mut revision = self.projection.last_revision;
        let result = self.core.revision().and_then(|current| {
            revision = current;
            self.sync()
        });
        self.projection.finish(revision, Instant::now(), &result);
    }

    /// 为当前显示轮次获取已登记证据；真正的读取失败保留在界面上。
    fn reload_evidence_index(&mut self) {
        self.evidence_index.clear();
        self.evidence_errors.clear();
        let Some(task) = &self.selected_task else {
            return;
        };
        let outcomes =
            load_visible_evidence(self.rows(), self.selected_run.as_deref(), |run, step| {
                self.core.evidence_index(task, run, step)
            });
        for (key, result) in outcomes {
            match result {
                Ok(entries) => {
                    self.evidence_index.insert(key, entries);
                }
                Err(error) => {
                    self.evidence_errors.insert(key, format!("{error:#}"));
                }
            }
        }
    }

    fn sync(&mut self) -> anyhow::Result<()> {
        if self.today.is_some() {
            self.today = Some(self.core.today()?);
        }
        let repos = self.core.repositories()?;
        let tasks = self.core.tasks()?;
        self.engines = self.core.engines()?;
        self.mcps = self.core.mcp_servers()?;
        self.templates = self.core.mcp_templates()?;
        if !self
            .engines
            .iter()
            .any(|engine| engine.id == self.selected_engine)
        {
            self.selected_engine = vela_core::kernel::ENGINE_ID.into();
        }
        let added = self.projection.refresh(
            tasks
                .iter()
                .map(|task| (task.id.as_str(), task.state == "SLEEPING_DONE")),
            self.selected_task.as_deref(),
            |task, cursor| self.core.events(task, cursor),
        )?;
        let verify_keys: Vec<String> = self
            .rows()
            .iter()
            .filter_map(|row| match &row.kind {
                RowKind::Verify { run, step, .. } => Some(format!("{run}:{step}")),
                _ => None,
            })
            .collect();
        self.evidence_focus
            .retain(|key, _| verify_keys.contains(key));
        self.projection
            .transcripts
            .retain(|key, _| tasks.iter().any(|task| task.id == *key));
        self.reload_evidence_index();
        self.saved_drafts
            .retain(|key, _| tasks.iter().any(|task| task.id == *key));
        self.repos = repos;
        self.tasks = tasks;
        if let Some(desktop) = &mut self.desktop {
            if let Err(error) = desktop.attention(!self.projection.approvals.is_empty(), added) {
                self.error = format!("{error:#}");
            }
        }
        if self.selected_repo.is_none() {
            self.selected_repo = self.repos.first().map(|repo| repo.id.clone());
        }
        if self
            .selected_task
            .as_ref()
            .is_some_and(|id| !self.tasks.iter().any(|task| &task.id == id))
        {
            self.selected_task = None;
        }
        if let Some(repo) = self.selected_repo.clone() {
            self.trusted = false;
            self.trust_hash.clear();
            match self.core.preview(&repo) {
                Ok((hash, trusted)) => {
                    self.trusted = hash == trusted;
                    self.trust_hash = hash;
                }
                Err(error) => self.error = format!("读取仓库配置失败：{error:#}"),
            }
        }
        if let Some(id) = &self.selected_task {
            let seq = self.projection.transcripts[id].diff_seq;
            if self.screen == Screen::Focus && self.right_tab == 0 && seq != self.diff_seq {
                self.diff_lines = parse_diff(&self.core.diff(id)?).into();
                self.diff_seq = seq;
            }
        } else {
            self.diff_lines = Arc::default();
        }
        Ok(())
    }

    fn open_task(&mut self, id: &str, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_task.as_deref() != Some(id) {
            let draft = self
                .saved_drafts
                .remove(id)
                .unwrap_or_else(|| Draft::new(window, cx));
            let old = std::mem::replace(&mut self.draft, draft);
            if let Some(previous) = self.selected_task.replace(id.to_owned()) {
                self.saved_drafts.insert(previous, old);
            }
            self.diff_lines = Arc::default();
            self.terminal_text.clear();
            self.right_tab = 0;
            self.evidence_focus.clear();
            self.expanded_tools.clear();
            if let Some(task) = self.task() {
                self.selected_repo = Some(task.repo);
            }
        }
        self.subscribe_terminal(window, cx);
        self.screen = screen;
        self.sidebar_collapsed = screen == Screen::Focus;
        self.diff_seq = -1;
        self.reload(cx);
        cx.notify();
    }

    fn subscribe_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal_subscription = Some(cx.subscribe_in(
            &self.draft.terminal,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.terminal_send(window, cx);
                }
            },
        ));
    }

    fn terminal_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.task() else {
            return;
        };
        let text = self.draft.terminal.read(cx).value().to_string();
        if text.is_empty() {
            return;
        }
        let mut bytes = text.into_bytes();
        bytes.push(b'\r');
        match self
            .core
            .windows()
            .and_then(|core| core.terminal_write(&task.id, &bytes))
        {
            Ok(()) => {
                self.draft
                    .terminal
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.error.clear();
            }
            Err(error) => self.error = error.to_string(),
        }
        cx.notify();
    }

    fn terminal_open(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.task() else {
            return;
        };
        match self
            .core
            .windows()
            .and_then(|core| core.terminal_open(&task.id, 30, 120))
        {
            Ok(_) => {
                self.error.clear();
                self.terminal_text.clear();
            }
            Err(error) => self.error = error.to_string(),
        }
        self.reload(cx);
        cx.notify();
    }

    fn terminal_close(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.task() else {
            return;
        };
        match self
            .core
            .windows()
            .and_then(|core| core.terminal_close(&task.id, "用户关闭"))
        {
            Ok(_) => self.terminal_text.clear(),
            Err(error) => self.error = error.to_string(),
        }
        self.reload(cx);
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.draft.prompt.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        self.error.clear();
        let result = (|| -> anyhow::Result<()> {
            let id = if let Some(task) = self.task() {
                task.id
            } else {
                let repo = self
                    .selected_repo
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("先添加一个 Git 仓库"))?;
                let title = text.chars().take(36).collect::<String>();
                let id = self.core.create(&repo, &title, false)?;
                self.selected_task = Some(id.clone());
                id
            };
            self.core.prompt(&id, text.trim())
        })();
        match result {
            Ok(()) => {
                self.draft
                    .prompt
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.reload(cx);
            }
            Err(error) => self.error = error.to_string(),
        }
        cx.notify();
    }

    fn follow_up(&mut self, steer: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.task() else {
            return;
        };
        let text = self.draft.prompt.read(cx).value().to_string();
        let result = if steer {
            self.core.steer(&task.id, &text)
        } else {
            self.core.queue(&task.id, &text)
        };
        match result {
            Ok(()) => {
                self.error.clear();
                self.draft
                    .prompt
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.reload(cx);
            }
            Err(error) => self.error = error.to_string(),
        }
        cx.notify();
    }

    fn prompt_actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let actions = h_flex().gap(px(space::S6));
        if let Some(task) = self.task() {
            if task.slot.is_none() {
                return actions.child(sleep_button(&task, cx));
            }
            if task.accepting_prompts || task.state == "VERIFYING" {
                let actions = actions.child(
                    Button::new("stop-turn")
                        .outline()
                        .small()
                        .label("停止")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Err(error) = this.core.stop(&task.id) {
                                this.error = error.to_string();
                            }
                            this.reload(cx);
                            cx.notify();
                        })),
                );
                if !task.accepting_prompts {
                    return actions;
                }
                return actions
                    .child(
                        Button::new("steer-turn")
                            .outline()
                            .small()
                            .label("插话")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.follow_up(true, window, cx)),
                            ),
                    )
                    .child(
                        Button::new("queue-turn")
                            .primary()
                            .small()
                            .label("排队发送")
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.follow_up(false, window, cx)
                                }),
                            ),
                    );
            }
        }
        actions.child(
            Button::new("send-turn")
                .primary()
                .small()
                .icon(IconName::ArrowUp)
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
        )
    }

    fn create_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.selected_repo.clone() else {
            self.error = "先添加仓库".into();
            cx.notify();
            return;
        };
        let title = self.title.read(cx).value().to_string();
        let title = if title.trim().is_empty() {
            "新任务"
        } else {
            title.trim()
        };
        match self
            .core
            .create_with_engine(&repo, title, true, Some(&self.selected_engine))
        {
            Ok(id) => {
                self.title
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.show_new_task = false;
                self.open_task(&id, Screen::Agents, window, cx);
            }
            Err(error) => self.error = error.to_string(),
        }
        cx.notify();
    }

    fn add_engine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.engine_name.read(cx).value().to_string();
        let command = self.engine_command.read(cx).value().to_string();
        let args = self
            .engine_args
            .read(cx)
            .value()
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        match self
            .core
            .add_engine(&name, std::path::Path::new(command.trim()), &args)
        {
            Ok(id) => {
                self.selected_engine = id;
                for input in [&self.engine_name, &self.engine_command, &self.engine_args] {
                    input.update(cx, |state, cx| state.set_value("", window, cx));
                }
                self.reload(cx);
            }
            Err(error) => self.error = error.to_string(),
        }
        cx.notify();
    }

    fn probe_engine(&mut self, id: String, cx: &mut Context<Self>) {
        let core = self.core.clone();
        let probe = cx
            .background_executor()
            .spawn(async move { core.probe_engine(&id) });
        cx.spawn(async move |this, cx| match probe.await {
            Ok(engine) => {
                let _ = this.update(cx, |this, cx| {
                    this.selected_engine = engine.id;
                    this.error.clear();
                    this.reload(cx);
                    cx.notify();
                });
            }
            Err(error) => {
                let _ = this.update(cx, |this, cx| {
                    this.error = format!("引擎探针失败：{error:#}");
                    this.reload(cx);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn add_mcp_template(&mut self, preset: &str, cx: &mut Context<Self>) {
        match self.core.add_mcp_template(preset) {
            Ok(_) => {
                self.error.clear();
                self.reload(cx);
            }
            Err(error) => self.error = error.to_string(),
        }
        cx.notify();
    }

    fn probe_mcp(&mut self, id: String, cx: &mut Context<Self>) {
        let core = self.core.clone();
        let probe = cx
            .background_executor()
            .spawn(async move { core.probe_mcp(&id) });
        cx.spawn(async move |this, cx| match probe.await {
            Ok(_) => {
                let _ = this.update(cx, |this, cx| {
                    this.error.clear();
                    this.reload(cx);
                    cx.notify();
                });
            }
            Err(error) => {
                let _ = this.update(cx, |this, cx| {
                    this.error = format!("MCP 探针失败：{error:#}");
                    this.reload(cx);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn add_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.read(cx).value().to_string();
        if path.trim().is_empty() {
            return;
        }
        match self.core.register(std::path::Path::new(path.trim())) {
            Ok(id) => {
                self.selected_repo = Some(id);
                self.path
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.show_repo = false;
                self.reload(cx);
            }
            Err(error) => self.error = error.to_string(),
        }
        cx.notify();
    }

    fn decide(&mut self, request: &str, choice: &str, cx: &mut Context<Self>) {
        match self.core.decide(request, choice) {
            Ok(()) => self.reload(cx),
            Err(error) => self.error = error.to_string(),
        }
        cx.notify();
    }

    fn verify(&mut self, tier: &str, cx: &mut Context<Self>) {
        let Some(task) = self.task() else {
            return;
        };
        if task.state == "VERIFYING" {
            self.error = "验收正在运行，请等待完成再重新运行".to_owned();
            cx.notify();
            return;
        }
        let core = self.core.clone();
        let id = task.id.clone();
        let tier = tier.to_owned();
        let execution = cx
            .background_executor()
            .spawn(async move { core.verify(id, tier) });
        cx.spawn(async move |this, cx| {
            if let Err(error) = execution.await {
                let _ = this.update(cx, |this, cx| {
                    this.error = format!("{} 验收失败：{error:#}", task.title);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn add_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, line)) = self.draft.selected_line.clone() else {
            return;
        };
        let text = self.draft.comment.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        self.draft.comments.push(Comment {
            path,
            line,
            text: text.trim().into(),
        });
        self.draft
            .comment
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    fn send_comments(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.task() else {
            return;
        };
        if self.draft.comments.is_empty() {
            return;
        }
        let mut text = String::from("请处理以下审查意见：\n");
        for comment in &self.draft.comments {
            text.push_str(&format!(
                "- {}:{} — {}\n",
                comment.path, comment.line, comment.text
            ));
        }
        match self.core.prompt(&task.id, &text) {
            Ok(()) => {
                self.draft.comments.clear();
                self.reload(cx);
            }
            Err(error) => self.error = error.to_string(),
        }
        cx.notify();
    }

    fn preview_evidence(
        &mut self,
        run: &str,
        step: u64,
        name: &str,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        use base64::Engine as _;
        use std::io::Write;
        let Some(task) = self.task() else {
            return Ok(());
        };
        let encoded = self.core.evidence(&task.id, run, step, name)?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(encoded)?;
        let extension = name
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let picture = match extension.as_str() {
            "png" => Some(ImageFormat::Png),
            "jpeg" | "jpg" => Some(ImageFormat::Jpeg),
            "webp" => Some(ImageFormat::Webp),
            _ => None,
        };
        self.draft.evidence = Some(if let Some(format) = picture {
            let image = Arc::new(Image::from_bytes(format, bytes));
            self.thumbs
                .insert(format!("{run}:{step}:{name}"), image.clone());
            Preview::Picture(image)
        } else if matches!(extension.as_str(), "html" | "htm") {
            let mut file = tempfile::Builder::new().suffix(".html").tempfile()?;
            file.write_all(&bytes)?;
            file.flush()?;
            let url = url::Url::from_file_path(file.path())
                .map_err(|_| anyhow::anyhow!("预览路径无效"))?;
            cx.open_url(url.as_str());
            self.draft.html = Some(file);
            Preview::Text(format!("已交给外部浏览器：{name}"))
        } else if matches!(extension.as_str(), "md" | "markdown") {
            Preview::Markdown(String::from_utf8_lossy(&bytes).into_owned())
        } else {
            let limit = bytes.len().min(65536);
            let text = String::from_utf8_lossy(&bytes[..limit]);
            let note = if limit < bytes.len() {
                " · 仅显示前 64 KiB"
            } else {
                ""
            };
            Preview::Text(format!("{name}{note}\n{text}"))
        });
        Ok(())
    }
    pub(super) fn sidebar_visible(&self) -> bool {
        !self.sidebar_collapsed && self.screen != Screen::Focus
    }

    fn current_overlay_tag(&self) -> u8 {
        if self.show_commands {
            1
        } else if self.show_new_task {
            2
        } else if self.show_repo {
            3
        } else {
            0
        }
    }

    /// 在每次渲染前自动追踪顶层状态切换并推进动画代次计数，确保任一入口触发的
    /// 侧栏、视图、标签与弹层过渡都可平滑打断，且首次挂载保持静止落位。
    fn sync_motion_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sidebar_visible = self.sidebar_visible();
        let surface_key = (self.screen, self.selected_task.is_some());
        let right_tab = self.right_tab;
        let overlay_tag = self.current_overlay_tag();

        if !self.motion_initialized {
            self.prev_sidebar_visible = sidebar_visible;
            self.prev_surface_key = surface_key;
            self.prev_right_tab = right_tab;
            self.prev_overlay_tag = overlay_tag;
            self.motion_initialized = true;
            if overlay_tag != 0 {
                window.focus(&self.overlay_focus, cx);
            }
            return;
        }

        if sidebar_visible != self.prev_sidebar_visible {
            self.sidebar_anim_gen = self.sidebar_anim_gen.wrapping_add(1);
            self.prev_sidebar_visible = sidebar_visible;
        }
        if surface_key != self.prev_surface_key {
            self.screen_anim_gen = self.screen_anim_gen.wrapping_add(1);
            self.prev_surface_key = surface_key;
        }
        if right_tab != self.prev_right_tab {
            self.tab_anim_gen = self.tab_anim_gen.wrapping_add(1);
            self.prev_right_tab = right_tab;
        }
        if overlay_tag != self.prev_overlay_tag {
            if overlay_tag != 0 {
                self.overlay_anim_gen = self.overlay_anim_gen.wrapping_add(1);
                window.focus(&self.overlay_focus, cx);
            }
            self.prev_overlay_tag = overlay_tag;
        }
    }

    pub(super) fn is_tool_expanded(&self, key: &str) -> bool {
        self.expanded_tools.contains(key)
    }

    pub(super) fn toggle_tool(&mut self, key: impl Into<String>, cx: &mut Context<Self>) {
        let key = key.into();
        if !self.expanded_tools.remove(&key) {
            self.expanded_tools.insert(key);
        }
        cx.notify();
    }

    pub(super) fn dismiss_overlays(&mut self, cx: &mut Context<Self>) {
        self.show_commands = false;
        self.show_new_task = false;
        self.show_repo = false;
        self.today = None;
        self.memory = None;
        cx.notify();
    }
}

impl Render for VelaApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        WINDOW_ACTIVE.set(window.is_window_active());
        REDUCE_MOTION.set(cx.reduce_motion());
        self.sync_motion_state(window, cx);
        let content = match self.screen {
            Screen::Vela => {
                if self.task().is_some() {
                    self.chat(cx).into_any_element()
                } else {
                    self.home(cx).into_any_element()
                }
            }
            Screen::Agents => self.agents(cx).into_any_element(),
            Screen::Focus => self.focus(cx).into_any_element(),
        };
        let can_dismiss_error = self.projection.retry.is_none() && !self.error.is_empty();
        v_flex()
            .size_full()
            .bg(rgb(CANVAS))
            .text_color(rgb(INK))
            .font_family("Microsoft YaHei UI")
            .child(self.header(cx))
            .when(
                self.projection.retry.is_some() || !self.error.is_empty(),
                |this| {
                    this.child(
                        h_flex()
                            .flex_shrink_0()
                            .px(px(space::S16))
                            .py(px(space::S7))
                            .gap(px(space::S8))
                            .items_center()
                            .bg(rgb(RED_SOFT))
                            .border_b(px(1.))
                            .border_color(rgb(RED_BORDER))
                            .text_size(px(font::META))
                            .text_color(rgb(RED_TEXT))
                            .child(
                                Icon::new(IconName::CircleAlert)
                                    .with_size(px(14.))
                                    .text_color(rgb(RED_TEXT)),
                            )
                            .child(
                                div().flex_1().min_w_0().child(verify_text(
                                    self.projection
                                        .retry
                                        .as_ref()
                                        .map_or(&self.error, |retry| &retry.error)
                                        .clone(),
                                )),
                            )
                            .when_some(self.missing_core.clone(), |bar, name| {
                                bar.child(
                                    Button::new("install-wsl-core")
                                        .outline()
                                        .small()
                                        .label(format!("安装核心并连接 {name}"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.switch(name.clone(), true, window, cx)
                                        })),
                                )
                            })
                            .when(can_dismiss_error, |bar| {
                                bar.child(
                                    div()
                                        .id("dismiss-error")
                                        .size(px(22.))
                                        .rounded(px(radius::CHIP))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(rgb(RED_TEXT))
                                        .hover(|style| style.bg(rgb(RED_BORDER)))
                                        .active(|style| style.bg(rgb(RED_BORDER)).opacity(0.85))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.error.clear();
                                            cx.notify();
                                        }))
                                        .child(Icon::new(IconName::Close).with_size(px(12.))),
                                )
                            })
                            .with_animation("root-error-banner", motion::fade_anim(), |el, t| {
                                el.opacity(0.4 + 0.6 * t)
                            }),
                    )
                },
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .when(self.sidebar_visible(), |this| this.child(self.sidebar(cx)))
                    .child(content),
            )
            .children(self.overlay(cx))
    }
}

fn has_new_request(previous: &[Approval], current: &[Approval]) -> bool {
    current.iter().any(|approval| {
        !previous
            .iter()
            .any(|old| old.task == approval.task && old.request == approval.request)
    })
}

fn format_kernel_interrupt(data: &serde_json::Value) -> String {
    let kind = data["kind"].as_str().unwrap_or_default();
    let reason = data["reason"].as_str().unwrap_or_default().trim();
    let prefix = match kind {
        "user_stop" => "已停止",
        "user_cancel" => "已取消",
        "model_error" => "模型中断",
        "crash_reopen" => "重启恢复",
        _ => "任务中断",
    };
    if reason.is_empty() || reason.trim_end_matches('。') == prefix {
        prefix.into()
    } else {
        format!("{prefix}：{reason}")
    }
}

fn format_kernel_compacted(data: &serde_json::Value) -> String {
    let mode = data["mode"].as_str().unwrap_or("truncate");
    let reason = data["reason"].as_str().unwrap_or_default();
    let label = match (reason, mode) {
        ("manual", _) => "上下文已手动压缩（游标截断）",
        (_, "summary") => "上下文已自动压缩（交接摘要）",
        ("summary_failed", _) => "上下文已自动压缩（降级截断）",
        _ => "上下文已压缩（游标截断）",
    };
    let mut parts = vec![label.to_owned()];
    if let Some(removed) = data["removed"].as_u64() {
        parts.push(format!("移出 {removed} 条历史"));
    }
    if let Some(fallback) = data["fallbackReason"]
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        let single_line = fallback.lines().next().unwrap_or(fallback).trim();
        if !single_line.is_empty() {
            parts.push(single_line.to_owned());
        }
    }
    parts.join(" · ")
}

fn is_duplicate_interrupt_system(reason: &str, chunk: &str) -> bool {
    let reason = reason.trim();
    let chunk = chunk.trim();
    if reason.is_empty() || chunk.is_empty() {
        return false;
    }
    chunk == reason
        || chunk == format!("{reason}。")
        || (!reason.trim_end_matches('。').is_empty()
            && chunk.trim_end_matches('。') == reason.trim_end_matches('。'))
}

impl Transcript {
    fn apply(&mut self, task: &str, events: &[Event]) {
        let rows = &mut self.rows;
        for event in events {
            if event.task != task || event.seq <= self.cursor {
                continue;
            }
            self.cursor = event.seq;
            let pending_interrupt = self.pending_interrupt_reason.take();
            if matches!(
                event.kind.as_str(),
                "task.state_changed"
                    | "tool.result"
                    | "checkpoint.created"
                    | "verify.result"
                    | "git.committed"
            ) {
                self.diff_seq = event.seq;
            }
            if event.kind == "permission.request" {
                self.approval = Some(Approval {
                    task: task.into(),
                    request: event.data["reqId"].as_str().unwrap_or_default().into(),
                    target: event.data["target"].as_str().unwrap_or_default().into(),
                    rule: event.data["ruleName"].as_str().unwrap_or_default().into(),
                    reason: event.data["reason"].as_str().unwrap_or_default().into(),
                    session: event.data["allowSessionOption"].as_bool().unwrap_or(false),
                });
            } else if event.kind == "permission.decision"
                && self
                    .approval
                    .as_ref()
                    .is_some_and(|approval| event.data["reqId"] == approval.request)
            {
                self.approval = None;
            }
            let instruction = event.data["queueId"]
                .as_str()
                .or_else(|| event.data["steerId"].as_str());
            if let Some(id) = instruction {
                rows.retain(|row| !matches!(&row.kind, RowKind::Pending { id: pending, .. } if pending == id));
            }
            match event.kind.as_str() {
                "git.committed" => rows.push(Row {
                    kind: RowKind::System(format!(
                        "已提交到本地分支 {} · {}",
                        event.data["branch"].as_str().unwrap_or_default(),
                        event.data["commit"]
                            .as_str()
                            .unwrap_or_default()
                            .chars()
                            .take(10)
                            .collect::<String>()
                    )),
                }),
                "prompt.queued" | "prompt.dispatching" | "prompt.steer_requested" => {
                    let label = match event.kind.as_str() {
                        "prompt.queued" => "已排队",
                        "prompt.dispatching" => "交接中",
                        _ => "插话待确认",
                    };
                    rows.push(Row {
                        kind: RowKind::Pending {
                            id: instruction.unwrap_or_default().into(),
                            label: format!(
                                "{label} · {}",
                                event.data["text"].as_str().unwrap_or_default()
                            ),
                        },
                    });
                }
                "prompt.steered" => rows.push(Row {
                    kind: RowKind::User(format!(
                        "本轮插话 · {}",
                        event.data["text"].as_str().unwrap_or_default()
                    )),
                }),
                "prompt.steer_rejected" => rows.push(Row {
                    kind: RowKind::System(format!(
                        "插话未确认：{}",
                        event.data["reason"].as_str().unwrap_or_default()
                    )),
                }),
                "prompt.delivery_unknown" => rows.push(Row {
                    kind: RowKind::System(format!(
                        "无法确认追问是否送达，未自动重发：{} · {}",
                        event.data["text"].as_str().unwrap_or_default(),
                        event.data["reason"].as_str().unwrap_or_default()
                    )),
                }),
                "prompt.cancelled" => rows.push(Row {
                    kind: RowKind::System(format!(
                        "排队消息未发送：{}",
                        event.data["reason"].as_str().unwrap_or_default()
                    )),
                }),
                "kernel.interrupt" => {
                    self.pending_manual_compact_turn = None;
                    let reason = event.data["reason"].as_str().unwrap_or_default().trim();
                    self.pending_interrupt_reason = (!reason.is_empty()).then(|| reason.to_owned());
                    rows.push(Row {
                        kind: RowKind::System(format_kernel_interrupt(&event.data)),
                    });
                }
                "kernel.compacted" => {
                    self.pending_manual_compact_turn = (event.data["reason"].as_str()
                        == Some("manual"))
                    .then(|| event.data["turnId"].as_str())
                    .flatten()
                    .filter(|turn| !turn.is_empty())
                    .map(str::to_owned);
                    rows.push(Row {
                        kind: RowKind::System(format_kernel_compacted(&event.data)),
                    });
                }
                "task.state_changed" => {
                    self.pending_manual_compact_turn = None;
                }
                "message.delta" => {
                    let role = event.data["role"].as_str().unwrap_or("agent");
                    let text = event.data["chunk"].as_str().unwrap_or_default().to_owned();
                    if text.is_empty() {
                        continue;
                    }
                    if role == "agent" {
                        if self
                            .pending_manual_compact_turn
                            .as_deref()
                            .is_some_and(|turn| {
                                event.data["turnId"].as_str() == Some(turn)
                                    && text.trim_start().starts_with("compact {")
                            })
                        {
                            self.pending_manual_compact_turn = None;
                            continue;
                        }
                        if let Some(Row {
                            kind: RowKind::Agent(existing),
                        }) = rows.last_mut()
                        {
                            existing.push_str(&text);
                        } else {
                            rows.push(Row {
                                kind: RowKind::Agent(text),
                            });
                        }
                    } else if role == "user" {
                        self.pending_manual_compact_turn = None;
                        rows.push(Row {
                            kind: RowKind::User(text),
                        });
                    } else {
                        if pending_interrupt
                            .as_deref()
                            .is_some_and(|reason| is_duplicate_interrupt_system(reason, &text))
                        {
                            continue;
                        }
                        rows.push(Row {
                            kind: RowKind::System(text),
                        });
                    }
                }
                "tool.call" => rows.push(Row {
                    kind: RowKind::Tool {
                        call: event.data["callId"].as_str().unwrap_or_default().into(),
                        label: event.data["summaryLabel"]
                            .as_str()
                            .unwrap_or("工具调用")
                            .into(),
                        status: "运行中".into(),
                    },
                }),
                "tool.result" => {
                    let call = event.data["callId"].as_str().unwrap_or_default();
                    if let Some(Row {
                        kind: RowKind::Tool { status, .. },
                    }) = rows
                        .iter_mut()
                        .rev()
                        .find(|row| matches!(&row.kind, RowKind::Tool { call: c, .. } if c == call))
                    {
                        *status = format!(
                            "{} · {}ms",
                            event.data["status"].as_str().unwrap_or("completed"),
                            event.data["durationMs"].as_u64().unwrap_or_default()
                        );
                    }
                }
                "review.result" => rows.push(Row {
                    kind: RowKind::System(
                        event.data["report"]
                            .as_str()
                            .unwrap_or("审查结果异常")
                            .into(),
                    ),
                }),
                "verify.error" => rows.push(Row {
                    kind: RowKind::System(
                        event.data["reason"].as_str().unwrap_or("验收失败").into(),
                    ),
                }),
                "verify.result" => {
                    let status = event.data["status"].as_str().unwrap_or("running");
                    let name = event.data["stepName"].as_str().unwrap_or("验收").to_owned();
                    let key = format!("{}:{}", event.data["runId"], event.data["stepIndex"]);
                    let row = Row {
                        kind: RowKind::Verify {
                            key: key.clone(),
                            run: event.data["runId"].as_str().unwrap_or_default().into(),
                            tier: event.data["tier"].as_str().unwrap_or_default().into(),
                            step: event.data["stepIndex"].as_u64().unwrap_or_default(),
                            hook: event.data["hook"].as_bool().unwrap_or(false),
                            optional: event.data["optional"].as_bool().unwrap_or(false),
                            exit: event.data["exitCode"].as_i64(),
                            files: event.data["artifactPaths"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|path| path.as_str().map(String::from))
                                .collect(),
                            name,
                            status: status.into(),
                            duration: event.data["durationMs"].as_u64().unwrap_or_default(),
                            log: event.data["logTail"].as_str().unwrap_or_default().into(),
                        },
                    };
                    if let Some(existing) = rows.iter_mut().rev().find(
                        |row| matches!(&row.kind, RowKind::Verify { key: existing, .. } if existing == &key),
                    ) {
                        *existing = row;
                    } else {
                        rows.push(row);
                    }
                }
                _ => {}
            }
        }
    }
}

fn parse_diff(diff: &str) -> Vec<DiffLine> {
    let mut lines = vec![];
    let mut path = String::new();
    let mut old = 0u32;
    let mut new = 0u32;
    for text in diff.lines() {
        if let Some(rest) = text.strip_prefix("diff --git ") {
            if let Some(b) = rest.split(" b/").nth(1) {
                path = b.to_owned();
            }
            lines.push(DiffLine {
                text: text.into(),
                kind: ' ',
                old: None,
                new: None,
                path: path.clone(),
            });
            continue;
        }
        if text.starts_with("@@") {
            let mut parts = text.split(' ');
            let old_part = parts
                .find(|part| part.starts_with('-'))
                .unwrap_or("-0")
                .trim_start_matches('-');
            let new_part = parts
                .find(|part| part.starts_with('+'))
                .unwrap_or("+0")
                .trim_start_matches('+');
            old = old_part
                .split(',')
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            new = new_part
                .split(',')
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            lines.push(DiffLine {
                text: text.into(),
                kind: '@',
                old: None,
                new: None,
                path: path.clone(),
            });
            continue;
        }
        let (kind, old_no, new_no) = if text.starts_with('+') && !text.starts_with("+++") {
            let n = new;
            new += 1;
            ('+', None, Some(n))
        } else if text.starts_with('-') && !text.starts_with("---") {
            let n = old;
            old += 1;
            ('-', Some(n), None)
        } else if text.starts_with(' ') {
            let o = old;
            let n = new;
            old += 1;
            new += 1;
            (' ', Some(o), Some(n))
        } else {
            (' ', None, None)
        };
        lines.push(DiffLine {
            text: text.into(),
            kind,
            old: old_no,
            new: new_no,
            path: path.clone(),
        });
    }
    lines
}

#[cfg(test)]
mod headless;

#[cfg(test)]
mod tests {
    use super::{
        load_visible_evidence, visible_verify_run, Duration, Event, Instant, RowKind,
        TaskProjection, Transcript,
    };
    use serde_json::{json, Value};

    fn event(task: &str, seq: i64, kind: &str, data: Value) -> Event {
        Event {
            task: task.into(),
            seq,
            kind: kind.into(),
            data,
        }
    }

    #[test]
    fn projection_retries_the_same_revision_after_backoff() {
        let mut view = TaskProjection::default();
        let now = Instant::now();
        view.finish(1, now, &Ok(()));
        let failure = Err(anyhow::anyhow!("读取失败"));
        view.finish(2, now, &failure);
        assert!(!view.due(2, now));
        let next = now + Duration::from_millis(250);
        assert!(view.due(2, next));
        view.finish(2, next, &failure);
        assert!(!view.due(2, next + Duration::from_millis(250)));
        assert!(view.due(2, next + Duration::from_millis(500)));
        view.finish(2, next, &Ok(()));
        assert!(!view.due(2, next + Duration::from_secs(10)));
        assert!(view.due(3, next));
    }

    #[test]
    fn projection_keeps_the_previous_batch_on_read_failure() {
        let mut view = TaskProjection::default();
        let tasks = [("one", false), ("two", false), ("sleep", true)];
        let baseline = event("one", 1, "permission.request", json!({"reqId":"old"}));
        assert!(!view
            .refresh(tasks, None, |_, _| Ok(vec![baseline.clone()]))
            .unwrap());
        view.finish(1, Instant::now(), &Ok(()));
        let read = |task: &str, cursor: i64| {
            Ok(match task {
                "one" => vec![event(
                    task,
                    4,
                    "message.delta",
                    json!({"role":"agent","chunk":"甲"}),
                )],
                "two" => vec![event(task, 6, "permission.request", json!({"reqId":"new"}))],
                _ => vec![event(
                    task,
                    8,
                    "message.delta",
                    json!({"role":"agent","chunk":"补读"}),
                )],
            }
            .into_iter()
            .filter(|item| item.seq > cursor)
            .collect())
        };
        assert!(view
            .refresh(tasks, Some("one"), |task, cursor| {
                anyhow::ensure!(task != "two", "读取失败");
                read(task, cursor)
            })
            .is_err());
        assert_eq!(view.transcripts["one"].cursor, 1);
        assert!(view.refresh(tasks, Some("one"), read).unwrap());
        assert!(!view.transcripts.contains_key("sleep"));
        for selected in ["two", "one", "sleep"] {
            assert!(!view.refresh(tasks, Some(selected), read).unwrap());
        }
        assert_eq!(view.transcripts["one"].rows.len(), 1);
        assert_eq!(view.transcripts["sleep"].cursor, 8);
        assert_eq!(view.approvals.len(), 2);
    }

    #[test]
    fn cursors_skip_replayed_chunks_and_keep_approvals_separate() {
        let events = [
            event("one", 1, "permission.request", json!({"reqId":"a"})),
            event("two", 4, "permission.request", json!({"reqId":"b"})),
            event("one", 7, "permission.decision", json!({"reqId":"stale"})),
            event("two", 9, "permission.decision", json!({"reqId":"b"})),
            event(
                "two",
                11,
                "message.delta",
                json!({"role":"agent","chunk":"好"}),
            ),
            event(
                "two",
                16,
                "message.delta",
                json!({"role":"agent","chunk":"的"}),
            ),
        ];
        let mut first = Transcript::default();
        let mut second = Transcript::default();
        first.apply("one", &events);
        second.apply("two", &events[..5]);
        second.apply("two", &events);
        assert_eq!(first.cursor, 7);
        assert_eq!(first.approval.unwrap().request, "a");
        assert_eq!(second.cursor, 16);
        assert!(second.approval.is_none());
        assert_eq!(second.rows.len(), 1);
        assert!(matches!(&second.rows[0].kind, RowKind::Agent(text) if text == "好的"));
        assert_eq!(second.diff_seq, 0);
    }

    #[test]
    fn hidden_background_tasks_keep_streaming_and_approvals_in_order() {
        let mut transcript = Transcript::default();
        let background = [
            event(
                "background",
                2,
                "message.delta",
                json!({"role":"agent","chunk":"后台"}),
            ),
            event(
                "background",
                5,
                "permission.request",
                json!({"reqId":"approval","target":"write.txt"}),
            ),
            event("other", 3, "permission.request", json!({"reqId":"other"})),
            event(
                "background",
                9,
                "message.delta",
                json!({"role":"agent","chunk":"继续"}),
            ),
        ];
        transcript.apply("background", &background[..2]);
        assert_eq!(transcript.cursor, 5);
        assert_eq!(transcript.approval.as_ref().unwrap().request, "approval");
        transcript.apply("background", &background);
        transcript.apply("background", &background);
        assert_eq!(transcript.cursor, 9);
        assert_eq!(transcript.rows.len(), 1);
        assert!(matches!(&transcript.rows[0].kind, RowKind::Agent(text) if text == "后台继续"));
        assert_eq!(transcript.approval.as_ref().unwrap().request, "approval");
        transcript.apply(
            "background",
            &[event(
                "background",
                10,
                "permission.decision",
                json!({"reqId":"approval","decision":"allow_once"}),
            )],
        );
        assert!(transcript.approval.is_none());
    }

    #[test]
    fn verify_steps_with_the_same_label_do_not_overwrite_other_runs() {
        let mut transcript = Transcript::default();
        for (seq, run, index, status) in [
            (1, "first", 0, "running"),
            (2, "first", 0, "passed"),
            (3, "first", 1, "timeout"),
            (4, "second", 0, "cancelled"),
        ] {
            transcript.apply(
                "task",
                &[event(
                    "task",
                    seq,
                    "verify.result",
                    json!({"runId":run,"stepIndex":index,"stepName":"测试","status":status}),
                )],
            );
        }
        let statuses = transcript
            .rows
            .iter()
            .map(|row| match &row.kind {
                RowKind::Verify { status, .. } => status.as_str(),
                _ => panic!("意外的消息类型"),
            })
            .collect::<Vec<_>>();
        assert_eq!(statuses, ["passed", "timeout", "cancelled"]);
    }

    fn verify_event(seq: i64, run: &str, step: u64, status: &str, files: &[&str]) -> Event {
        event(
            "task",
            seq,
            "verify.result",
            json!({"runId":run,"stepIndex":step,"status":status,"artifactPaths":files}),
        )
    }

    #[test]
    fn switching_verify_runs_loads_evidence_for_the_visible_run() {
        let mut transcript = Transcript::default();
        transcript.apply(
            "task",
            &[
                verify_event(1, "old", 0, "passed", &["old.png"]),
                verify_event(2, "new", 0, "passed", &["new.png"]),
            ],
        );

        for (selected, expected) in [(None, "new"), (Some("old"), "old"), (Some("gone"), "new")] {
            assert_eq!(
                visible_verify_run(&transcript.rows, selected),
                Some(expected)
            );
            let mut calls = Vec::new();
            let results = load_visible_evidence(&transcript.rows, selected, |run, step| {
                calls.push((run.to_owned(), step));
                Ok(vec![format!("{run}.png")])
            });
            assert_eq!(calls, [(expected.to_owned(), 0)]);
            let [(key, entries)] = results.as_slice() else {
                panic!("expected evidence from exactly one step");
            };
            assert_eq!(key, &format!("{expected}:0"));
            assert_eq!(entries.as_ref().unwrap(), &[format!("{expected}.png")]);
        }
    }

    #[test]
    fn empty_verify_steps_do_not_query_evidence_but_real_errors_survive() {
        let mut transcript = Transcript::default();
        transcript.apply(
            "task",
            &[
                verify_event(1, "run", 0, "skipped", &[]),
                verify_event(2, "run", 1, "passed", &[]),
                verify_event(3, "run", 2, "running", &[]),
                verify_event(4, "run", 3, "running", &[]),
                verify_event(5, "run", 3, "passed", &["missing.png"]),
            ],
        );

        let mut calls = Vec::new();
        let results = load_visible_evidence::<()>(&transcript.rows, None, |_, step| {
            calls.push(step);
            anyhow::bail!("证据缺失：missing.png")
        });
        assert_eq!(calls, [3]);
        assert_eq!(results.len(), 4);
        assert!(results[..3]
            .iter()
            .all(|(_, entries)| entries.as_ref().is_ok_and(Vec::is_empty)));
        assert_eq!(results[3].0, "run:3");
        assert_eq!(
            results[3].1.as_ref().unwrap_err().to_string(),
            "证据缺失：missing.png"
        );
    }

    #[test]
    fn verify_summary_follows_skipped_and_optional_rules() {
        let step = |status: &str, optional: bool| super::VerifyStep {
            run: "run".into(),
            tier: "fast".into(),
            step: 0,
            name: "检查".into(),
            status: status.into(),
            duration: 1000,
            log: String::new(),
            files: vec![],
            exit: Some(0),
            hook: false,
            optional,
        };
        assert_eq!(
            super::verify_summary(&[step("passed", false)]).1,
            "全部验收通过"
        );
        assert_eq!(
            super::verify_summary(&[step("passed", false), step("skipped", false)]).1,
            "全部通过（含 1 项跳过）"
        );
        assert_eq!(
            super::verify_summary(&[step("failed", true)]).1,
            "全部验收通过"
        );
        assert_eq!(
            super::verify_summary(&[step("failed", false)]).1,
            "验收失败 · 1 项未通过"
        );
        assert_eq!(super::verify_summary(&[step("running", false)]).1, "运行中");
    }

    #[test]
    fn queue_handoff_stays_visible_until_settled() {
        let mut transcript = Transcript::default();
        let events = [
            event(
                "one",
                1,
                "prompt.queued",
                json!({"queueId":"q","text":"追问"}),
            ),
            event(
                "one",
                2,
                "prompt.dispatching",
                json!({"queueId":"q","text":"追问"}),
            ),
            event(
                "one",
                3,
                "prompt.delivery_unknown",
                json!({"queueId":"q","text":"追问","reason":"进程中断"}),
            ),
        ];
        transcript.apply("one", &events[..2]);
        assert!(
            matches!(transcript.rows.as_slice(), [super::Row { kind: RowKind::Pending { label, .. } }] if label.contains("交接中"))
        );
        transcript.apply("one", &events);
        assert!(
            matches!(transcript.rows.as_slice(), [super::Row { kind: RowKind::System(text) }] if text.contains("无法确认") && text.contains("追问"))
        );
    }

    #[test]
    fn acknowledged_follow_ups_replace_only_their_own_pending_rows() {
        let mut transcript = Transcript::default();
        let events = [
            event(
                "one",
                1,
                "prompt.queued",
                json!({"queueId":"q","text":"追问"}),
            ),
            event(
                "one",
                2,
                "prompt.steer_requested",
                json!({"steerId":"s","text":"插话"}),
            ),
            event(
                "one",
                3,
                "prompt.steered",
                json!({"steerId":"s","text":"插话"}),
            ),
            event(
                "one",
                4,
                "message.delta",
                json!({"queueId":"q","role":"user","chunk":"追问"}),
            ),
            event(
                "one",
                5,
                "task.state_changed",
                json!({"nextState":"READY_FOR_REVIEW"}),
            ),
        ];
        transcript.apply("one", &events[..3]);
        assert!(matches!(&transcript.rows[0].kind, RowKind::Pending { id, .. } if id == "q"));
        transcript.apply("one", &events);
        assert_eq!(transcript.diff_seq, 5);
        assert_eq!(transcript.rows.len(), 2);
        assert!(
            matches!(&transcript.rows[0].kind, RowKind::User(text) if text == "本轮插话 · 插话")
        );
        assert!(matches!(&transcript.rows[1].kind, RowKind::User(text) if text == "追问"));
    }

    #[test]
    fn kernel_interrupt_renders_clear_reason_once_and_deduplicates_legacy_system_delta() {
        let mut transcript = Transcript::default();
        let batch_one = [
            event(
                "one",
                1,
                "message.delta",
                json!({"role":"system","chunk":"历史旧提示。"}),
            ),
            event(
                "one",
                2,
                "kernel.interrupt",
                json!({"turnId":"t1","kind":"user_stop","reason":"已停止"}),
            ),
            event(
                "one",
                3,
                "message.delta",
                json!({"role":"system","chunk":"已停止。","turnId":"legacy-1"}),
            ),
            event(
                "one",
                4,
                "kernel.interrupt",
                json!({"turnId":"t2","kind":"user_cancel","reason":"已取消"}),
            ),
            event(
                "one",
                5,
                "message.delta",
                json!({"role":"system","chunk":"已取消。","turnId":"legacy-2"}),
            ),
            event(
                "one",
                6,
                "kernel.interrupt",
                json!({"turnId":"t3","kind":"model_error","reason":"自研内核中断：JSONL 格式无效"}),
            ),
        ];
        let batch_two = [
            event(
                "one",
                7,
                "message.delta",
                json!({"role":"system","chunk":"自研内核中断：JSONL 格式无效。","turnId":"legacy-3"}),
            ),
            event(
                "one",
                8,
                "message.delta",
                json!({"role":"system","chunk":"L3 硬拦截：禁止写系统目录","turnId":"deny-1"}),
            ),
            event(
                "one",
                9,
                "kernel.interrupt",
                json!({"turnId":"t4","kind":"crash_reopen","reason":"上次任务已中断，未重放写入或命令。"}),
            ),
            event(
                "one",
                10,
                "message.delta",
                json!({"role":"system","chunk":"上次任务已中断，未重放写入或命令。","turnId":"legacy-4"}),
            ),
        ];

        transcript.apply("one", &batch_one);
        transcript.apply("one", &batch_two);

        let lines: Vec<&str> = transcript
            .rows
            .iter()
            .map(|row| match &row.kind {
                RowKind::System(text) => text.as_str(),
                _ => panic!("预期仅渲染系统提示行"),
            })
            .collect();
        assert_eq!(
            lines,
            [
                "历史旧提示。",
                "已停止",
                "已取消",
                "模型中断：自研内核中断：JSONL 格式无效",
                "L3 硬拦截：禁止写系统目录",
                "重启恢复：上次任务已中断，未重放写入或命令。",
            ]
        );
    }

    #[test]
    fn kernel_compacted_renders_summary_truncate_and_manual_once() {
        let mut transcript = Transcript::default();
        let events = [
            event(
                "one",
                1,
                "kernel.compacted",
                json!({
                    "turnId":"t1",
                    "mode":"summary",
                    "summary":"已完成决策：保留蓝色按钮",
                    "removed":6,
                    "preserved":3,
                    "historyRetainedOnDisk":true,
                    "reason":"context_watermark"
                }),
            ),
            event(
                "one",
                2,
                "message.delta",
                json!({"role":"agent","chunk":"按摘要继续。","turnId":"t1"}),
            ),
            event(
                "one",
                3,
                "kernel.compacted",
                json!({
                    "turnId":"t2",
                    "mode":"truncate",
                    "summary":null,
                    "removed":4,
                    "preserved":3,
                    "historyRetainedOnDisk":true,
                    "reason":"summary_failed",
                    "fallbackReason":"摘要请求超时\n附加日志"
                }),
            ),
            event(
                "one",
                4,
                "message.delta",
                json!({"role":"agent","chunk":"降级后继续。","turnId":"t2"}),
            ),
            event(
                "one",
                5,
                "message.delta",
                json!({"role":"user","chunk":"/compact","turnId":"t3"}),
            ),
            event(
                "one",
                6,
                "kernel.compacted",
                json!({
                    "turnId":"t3",
                    "mode":"truncate",
                    "summary":null,
                    "removed":2,
                    "preserved":3,
                    "historyRetainedOnDisk":true,
                    "reason":"manual"
                }),
            ),
            event("one", 7, "kernel.usage", json!({"turnId":"t3","input":10})),
            event(
                "one",
                8,
                "message.delta",
                json!({
                    "role":"agent",
                    "chunk":"compact {\"historyRetainedOnDisk\":true,\"preserved\":3,\"removedMessages\":2}",
                    "turnId":"t3"
                }),
            ),
            event(
                "one",
                9,
                "task.state_changed",
                json!({"nextState":"READY_FOR_REVIEW"}),
            ),
        ];

        transcript.apply("one", &events);
        assert_eq!(transcript.rows.len(), 6);
        assert!(matches!(
            &transcript.rows[0].kind,
            RowKind::System(text) if text == "上下文已自动压缩（交接摘要） · 移出 6 条历史"
        ));
        assert!(matches!(
            &transcript.rows[1].kind,
            RowKind::Agent(text) if text == "按摘要继续。"
        ));
        assert!(matches!(
            &transcript.rows[2].kind,
            RowKind::System(text) if text == "上下文已自动压缩（降级截断） · 移出 4 条历史 · 摘要请求超时" && !text.contains('\n')
        ));
        assert!(matches!(
            &transcript.rows[3].kind,
            RowKind::Agent(text) if text == "降级后继续。"
        ));
        assert!(matches!(
            &transcript.rows[4].kind,
            RowKind::User(text) if text == "/compact"
        ));
        assert!(matches!(
            &transcript.rows[5].kind,
            RowKind::System(text) if text == "上下文已手动压缩（游标截断） · 移出 2 条历史"
        ));
    }
}
