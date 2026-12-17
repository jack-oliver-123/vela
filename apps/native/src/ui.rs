use crate::desktop::{Action as DesktopAction, Desktop};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    text::{MarkdownNode, TextView, TextViewStyle},
    v_flex, Disableable as _, Icon, Sizable as _, Theme, ThemeMode,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::StyleRefinement;
use gpui_kit::*;
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use vela_core::bridge::{self, Endpoint};
use vela_core::{Approval, Core, Engine, Event, EvidenceEntry, McpServer, Repository, Task};

use crate::theme::{
    font, motion, rgb, space, AMBER, APPROVAL_BG, APPROVAL_BORDER, BLUE, CANVAS, CYAN, DARK, GREEN,
    HAIRLINE, INK, MUTED, RED, SECONDARY, SIDEBAR, SLEEPING, SUBTLE, TITLEBAR,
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
    error: String,
    trust_hash: String,
    trusted: bool,
    terminal_text: String,
    terminal_subscription: Option<Subscription>,
}

impl VelaApp {
    pub fn new(core: Arc<Core>, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
            error,
            trust_hash: String::new(),
            trusted: false,
            terminal_text: String::new(),
            terminal_subscription: None,
        };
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

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let task = self.task();
        let title = match self.screen {
            Screen::Vela => task
                .as_ref()
                .map(|task| {
                    format!(
                        "{} / {}",
                        self.repo(&task.repo)
                            .map(|repo| repo.name)
                            .unwrap_or_default(),
                        task.title
                    )
                })
                .unwrap_or_else(|| "Vela".into()),
            Screen::Agents => "Agents · 总览".into(),
            Screen::Focus => task
                .as_ref()
                .map(|task| format!("Agents / {}", task.branch))
                .unwrap_or_else(|| "Agents".into()),
        };
        h_flex()
            .id("titlebar")
            .h(px(44.))
            .w_full()
            .items_center()
            .gap(px(space::S8))
            .pl(px(space::S10))
            .border_b(px(1.))
            .border_color(rgb(HAIRLINE))
            .bg(rgb(TITLEBAR))
            .child(
                div()
                    .size(px(28.))
                    .rounded(px(7.))
                    .bg(rgb(INK))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(CANVAS))
                    .text_size(px(15.))
                    .child("V"),
            )
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(rgb(SECONDARY))
                    .child(title),
            )
            .child(
                Button::new("environment")
                    .small()
                    .label(self.environment_name())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.command(DesktopAction::Palette, cx);
                        this.list_distros(cx);
                    })),
            )
            .child(
                div()
                    .id("commands")
                    .cursor_pointer()
                    .on_click(
                        cx.listener(|this, _, _, cx| this.command(DesktopAction::Palette, cx)),
                    )
                    .w(px(250.))
                    .h(px(28.))
                    .rounded(px(8.))
                    .bg(rgb(SUBTLE))
                    .flex()
                    .items_center()
                    .gap(px(space::S6))
                    .px(px(space::S9))
                    .child(
                        Icon::new(IconName::Search)
                            .with_size(px(13.))
                            .text_color(rgb(MUTED)),
                    )
                    .child(
                        div()
                            .text_size(px(font::META))
                            .text_color(rgb(MUTED))
                            .child("命令 · Ctrl+K"),
                    ),
            )
            .child(
                Button::new("new")
                    .primary()
                    .small()
                    .label("新建任务")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_new_task = true;
                        cx.notify();
                    })),
            )
            .child(window_button(
                IconName::WindowMinimize,
                WindowControlArea::Min,
            ))
            .child(window_button(
                IconName::WindowMaximize,
                WindowControlArea::Max,
            ))
            .child(window_button(
                IconName::WindowClose,
                WindowControlArea::Close,
            ))
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (color, status) = if self.core.disconnected() {
            (RED, "已断开 · 重选发行版连接")
        } else if self.projection.retry.is_some() {
            (AMBER, "同步失败")
        } else {
            (GREEN, "已连接")
        };
        let vela_active = self.screen != Screen::Agents;
        let agents_active = self.screen == Screen::Agents;
        let mut list = v_flex()
            .id("sidebar-list")
            .flex_1()
            .overflow_y_scroll()
            .px(px(space::S8))
            .gap(px(space::S2));
        for repo in &self.repos {
            let tasks = self
                .tasks
                .iter()
                .filter(|task| task.repo == repo.id)
                .collect::<Vec<_>>();
            list = list.child(
                h_flex()
                    .h(px(34.))
                    .items_center()
                    .gap(px(space::S7))
                    .px(px(space::S7))
                    .text_size(px(12.5))
                    .text_color(rgb(INK))
                    .child(
                        Icon::new(IconName::Folder)
                            .with_size(px(14.))
                            .text_color(rgb(SECONDARY)),
                    )
                    .child(div().truncate().child(repo.name.clone())),
            );
            for task in tasks {
                let id = task.id.clone();
                let active = self.selected_task.as_ref() == Some(&id);
                list = list.child(
                    div()
                        .id(format!("task-{id}"))
                        .h(px(32.))
                        .rounded(px(7.))
                        .px(px(space::S9))
                        .flex()
                        .items_center()
                        .gap(px(space::S6))
                        .when(active, |this| this.bg(rgb(0xECEAE6)))
                        .hover(|style| style.bg(rgb(SUBTLE)))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_task(&id, Screen::Vela, window, cx)
                        }))
                        .child(status_dot(
                            &task.state,
                            ElementId::Name(format!("sidebar-task-dot:{}", task.id).into()),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(rgb(INK))
                                .child(task.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(rgb(MUTED))
                                .child(relative_time(task.updated)),
                        ),
                );
            }
        }
        v_flex()
            .w(px(220.))
            .h_full()
            .flex_shrink_0()
            .border_r(px(1.))
            .border_color(rgb(HAIRLINE))
            .bg(rgb(SIDEBAR))
            .child(
                v_flex()
                    .px(px(space::S12))
                    .pt(px(space::S14))
                    .pb(px(space::S10))
                    .gap(px(space::S10))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(space::S6))
                            .text_size(px(font::LABEL))
                            .text_color(rgb(INK))
                            .id("sidebar-environment")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.command(DesktopAction::Palette, cx);
                                this.list_distros(cx);
                            }))
                            .child(self.environment_name())
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .with_size(px(13.))
                                    .text_color(rgb(SECONDARY)),
                            ),
                    )
                    .child(
                        h_flex()
                            .p(px(space::S3))
                            .rounded(px(9.))
                            .bg(rgb(0xECEAE6))
                            .gap(px(space::S2))
                            .child(segment("Vela", vela_active, Screen::Vela, cx))
                            .child(segment("Agents", agents_active, Screen::Agents, cx)),
                    ),
            )
            .child(list)
            .child(
                h_flex()
                    .h(px(34.))
                    .px(px(space::S14))
                    .border_t(px(1.))
                    .border_color(rgb(HAIRLINE))
                    .items_center()
                    .gap(px(space::S7))
                    .child(div().size(px(6.)).rounded_full().bg(rgb(color)))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(MUTED))
                            .child(format!("v{} · {status}", vela_core::VERSION)),
                    ),
            )
    }

    fn home(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let trust = if !self.trusted && self.selected_repo.is_some() {
            Some(self.trust_hash.clone())
        } else {
            None
        };
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(space::S24))
            .child(
                div()
                    .size(px(58.))
                    .rounded(px(14.))
                    .bg(rgb(INK))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(CANVAS))
                    .text_size(px(30.))
                    .child("∞"),
            )
            .child(
                div()
                    .mt(px(space::S26))
                    .text_size(px(32.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(INK))
                    .child("今天推进什么？"),
            )
            .child(
                div()
                    .mt(px(space::S10))
                    .text_size(px(13.5))
                    .text_color(rgb(SECONDARY))
                    .child("一个想法、一段报错或一份文档——剩下交给 Vela。"),
            )
            .child(
                div()
                    .mt(px(space::S26))
                    .w_full()
                    .max_w(px(640.))
                    .rounded(px(12.))
                    .border(px(1.))
                    .border_color(rgb(HAIRLINE))
                    .bg(rgb(CANVAS))
                    .child(
                        div().px(px(space::S14)).pt(px(space::S12)).child(
                            Textarea::new(&self.draft.prompt)
                                .appearance(false)
                                .bordered(false)
                                .h(px(72.)),
                        ),
                    )
                    .child(
                        h_flex()
                            .px(px(space::S12))
                            .pb(px(space::S10))
                            .items_center()
                            .gap(px(space::S8))
                            .child(
                                Icon::new(IconName::Paperclip)
                                    .with_size(px(14.))
                                    .text_color(rgb(SECONDARY)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(MUTED))
                                    .child("High"),
                            )
                            .child(div().ml_auto())
                            .child(
                                Button::new("send")
                                    .primary()
                                    .small()
                                    .icon(IconName::ArrowUp)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.send(window, cx)),
                                    ),
                            ),
                    ),
            )
            .when_some(trust, |this, hash| {
                this.child(
                    h_flex()
                        .mt(px(space::S12))
                        .w_full()
                        .max_w(px(640.))
                        .items_center()
                        .gap(px(space::S8))
                        .rounded(px(9.))
                        .bg(rgb(APPROVAL_BG))
                        .border(px(1.))
                        .border_color(rgb(APPROVAL_BORDER))
                        .px(px(space::S12))
                        .py(px(space::S8))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(11.5))
                                .text_color(rgb(SECONDARY))
                                .child("仓库配置尚未信任，创建受管任务前需核对 .vela.yaml。"),
                        )
                        .child(
                            Button::new("trust")
                                .outline()
                                .small()
                                .label("信任配置")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(repo) = this.selected_repo.clone() {
                                        if this.core.trust(&repo, &hash).is_ok() {
                                            this.reload(cx);
                                        }
                                    }
                                    cx.notify();
                                })),
                        ),
                )
            })
            .when(self.repos.is_empty(), |this| {
                this.child(
                    h_flex()
                        .mt(px(space::S14))
                        .gap(px(space::S8))
                        .w_full()
                        .max_w(px(640.))
                        .child(div().flex_1().child(Input::new(&self.path).h(px(32.))))
                        .child(
                            Button::new("add-repo")
                                .outline()
                                .small()
                                .label("添加 Git 仓库")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.add_repo(window, cx)),
                                ),
                        ),
                )
            })
    }

    fn chat(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let task_id = self.task().map(|task| task.id).unwrap_or_default();
        let mut body = v_flex()
            .id("chat-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(space::S28))
            .py(px(space::S22));
        if self.rows().is_empty() {
            body = body.child(
                div()
                    .py(px(space::S90))
                    .text_center()
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child("任务已建立。给 Agent 一个明确目标。"),
            );
        }
        for row in self.rows() {
            body = body.child(match &row.kind {
                RowKind::User(text) | RowKind::Pending { label: text, .. } => h_flex()
                    .justify_end()
                    .my(px(space::S8))
                    .child(
                        div()
                            .max_w(px(620.))
                            .rounded(px(12.))
                            .bg(rgb(SUBTLE))
                            .px(px(space::S14))
                            .py(px(space::S10))
                            .text_size(px(font::BODY))
                            .line_height(px(23.))
                            .child(text.clone()),
                    )
                    .into_any_element(),
                RowKind::Agent(text) => h_flex()
                    .gap(px(space::S10))
                    .my(px(space::S10))
                    .items_start()
                    .child(
                        div()
                            .size(px(24.))
                            .rounded(px(6.))
                            .bg(rgb(SUBTLE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("V"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .max_w(px(700.))
                            .text_size(px(font::BODY))
                            .line_height(px(23.))
                            .child(text.clone()),
                    )
                    .into_any_element(),
                RowKind::System(text) => div()
                    .my(px(space::S8))
                    .rounded(px(8.))
                    .border(px(1.))
                    .border_color(rgb(0xF5C2CC))
                    .bg(rgb(0xFFF7F8))
                    .px(px(space::S10))
                    .py(px(space::S7))
                    .text_size(px(font::META))
                    .text_color(rgb(0xA61B3B))
                    .child(verify_text(text.clone()))
                    .into_any_element(),
                RowKind::Tool {
                    call: _,
                    label,
                    status,
                } => h_flex()
                    .gap(px(space::S6))
                    .py(px(space::S3))
                    .text_size(px(font::META))
                    .text_color(rgb(MUTED))
                    .child(Icon::new(IconName::ChevronRight).with_size(px(11.)))
                    .child(Icon::new(IconName::Wrench).with_size(px(11.)))
                    .child(label.clone())
                    .child(format!("· {status}"))
                    .into_any_element(),
                RowKind::Verify {
                    name,
                    status,
                    duration,
                    log,
                    ..
                } => div()
                    .my(px(space::S6))
                    .child(
                        h_flex()
                            .gap(px(space::S6))
                            .text_size(px(font::META))
                            .text_color(verify_status(status).0)
                            .child(verify_status(status).1)
                            .child(name.clone())
                            .child(format!("· {duration}ms")),
                    )
                    .when(!log.is_empty() && status != "passed", |this| {
                        this.child(
                            div()
                                .mt(px(space::S4))
                                .rounded(px(6.))
                                .bg(rgb(TITLEBAR))
                                .p(px(space::S8))
                                .text_size(px(11.))
                                .text_color(rgb(SECONDARY))
                                .child(log.clone()),
                        )
                    })
                    .into_any_element(),
            });
        }
        let pending = self
            .projection
            .approvals
            .iter()
            .find(|approval| approval.task == task_id)
            .cloned();
        v_flex()
            .flex_1()
            .min_w_0()
            .child(body)
            .when_some(pending, |this, approval| {
                this.child(
                    div()
                        .px(px(space::S28))
                        .pb(px(space::S6))
                        .child(approval_card(&approval, cx)),
                )
            })
            .child(
                div()
                    .px(px(space::S28))
                    .pb(px(space::S18))
                    .pt(px(space::S8))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(760.))
                            .mx_auto()
                            .rounded(px(12.))
                            .border(px(1.))
                            .border_color(rgb(HAIRLINE))
                            .bg(rgb(CANVAS))
                            .child(
                                div().px(px(space::S12)).pt(px(space::S10)).child(
                                    Textarea::new(&self.draft.prompt)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(54.)),
                                ),
                            )
                            .child(
                                h_flex()
                                    .px(px(space::S10))
                                    .pb(px(space::S8))
                                    .items_center()
                                    .gap(px(space::S8))
                                    .child(
                                        Icon::new(IconName::Paperclip)
                                            .with_size(px(14.))
                                            .text_color(rgb(SECONDARY)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(rgb(MUTED))
                                            .child("工作区读写"),
                                    )
                                    .child(div().ml_auto())
                                    .child(self.prompt_actions(cx)),
                            ),
                    ),
            )
    }

    fn agents(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let working = self
            .tasks
            .iter()
            .filter(|task| task.state == "WORKING" || task.state == "VERIFYING")
            .cloned()
            .collect::<Vec<_>>();
        let review = self
            .tasks
            .iter()
            .filter(|task| task.state == "READY_FOR_REVIEW")
            .cloned()
            .collect::<Vec<_>>();
        let sleeping: Vec<_> = self
            .tasks
            .iter()
            .filter(|task| task.slot.is_none())
            .cloned()
            .collect();
        let mut body = v_flex()
            .id("agents-scroll")
            .flex_1()
            .overflow_y_scroll()
            .px(px(space::S28))
            .py(px(space::S22))
            .gap(px(space::S16));
        for approval in &self.projection.approvals {
            if let Some(task) = self.tasks.iter().find(|task| task.id == approval.task) {
                body = body.child(
                    div()
                        .rounded(px(12.))
                        .border(px(1.))
                        .border_color(rgb(APPROVAL_BORDER))
                        .bg(rgb(APPROVAL_BG))
                        .p(px(space::S16))
                        .child(
                            h_flex()
                                .gap(px(space::S7))
                                .items_center()
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(AMBER))
                                .child("● NEEDS YOU")
                                .child(approval_keys(approval, cx)),
                        )
                        .child(
                            div()
                                .mt(px(space::S8))
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!(
                                    "{} / {}",
                                    self.repo(&task.repo)
                                        .map(|repo| repo.name)
                                        .unwrap_or_default(),
                                    task.branch
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(SECONDARY))
                                .child(format!("{} · {}", approval.rule, approval.reason)),
                        )
                        .child(
                            div()
                                .mt(px(space::S8))
                                .rounded(px(7.))
                                .bg(rgb(CANVAS))
                                .border(px(1.))
                                .border_color(rgb(APPROVAL_BORDER))
                                .px(px(space::S9))
                                .py(px(space::S6))
                                .text_size(px(11.5))
                                .child(format!("$ {}", approval.target)),
                        )
                        .child(
                            h_flex()
                                .mt(px(space::S10))
                                .gap(px(space::S7))
                                .justify_end()
                                .child(
                                    Button::new(format!("deny-{}", approval.request))
                                        .outline()
                                        .small()
                                        .label("拒绝")
                                        .on_click(cx.listener({
                                            let request = approval.request.clone();
                                            move |this, _, _, cx| this.decide(&request, "deny", cx)
                                        })),
                                )
                                .when(approval.session, |row| {
                                    row.child(session_button(approval, cx))
                                })
                                .child(
                                    Button::new(format!("allow-{}", approval.request))
                                        .primary()
                                        .small()
                                        .label("允许一次")
                                        .on_click(cx.listener({
                                            let request = approval.request.clone();
                                            move |this, _, _, cx| {
                                                this.decide(&request, "allow_once", cx)
                                            }
                                        })),
                                ),
                        ),
                );
            }
        }
        for task in self.tasks.iter().filter(|task| {
            task.state == "NEEDS_YOU"
                && !self
                    .projection
                    .approvals
                    .iter()
                    .any(|approval| approval.task == task.id)
        }) {
            let id = task.id.clone();
            body = body.child(
                h_flex()
                    .gap(px(space::S10))
                    .p(px(space::S12))
                    .rounded(px(12.))
                    .bg(rgb(APPROVAL_BG))
                    .child(
                        div()
                            .text_color(rgb(AMBER))
                            .text_size(px(font::META))
                            .child("NEEDS YOU"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(font::LABEL))
                            .child(task.title.clone()),
                    )
                    .child(
                        Button::new(format!("verify-failed-{id}"))
                            .outline()
                            .small()
                            .label("查看验收结果")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_task(&id, Screen::Focus, window, cx);
                                this.right_tab = 1;
                            })),
                    ),
            );
        }
        body = body.child(
            h_flex()
                .gap(px(space::S16))
                .items_start()
                .child(column("WORKING", working, cx))
                .child(column("READY FOR REVIEW", review, cx)),
        );
        body.when(!sleeping.is_empty(), |body| {
            body.child(column("SLEEPING", sleeping, cx))
        })
    }

    fn focus(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let task = self.task();
        let mut transcript = v_flex()
            .id("focus-scroll")
            .w(px(520.))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .px(px(space::S24))
            .py(px(space::S18))
            .border_r(px(1.))
            .border_color(rgb(HAIRLINE));
        for row in self.rows() {
            transcript = transcript.child(match &row.kind {
                RowKind::User(text) | RowKind::Pending { label: text, .. } => h_flex()
                    .justify_end()
                    .my(px(space::S7))
                    .child(
                        div()
                            .max_w(px(440.))
                            .rounded(px(11.))
                            .bg(rgb(SUBTLE))
                            .px(px(space::S12))
                            .py(px(space::S9))
                            .text_size(px(font::LABEL))
                            .line_height(px(21.))
                            .child(text.clone()),
                    )
                    .into_any_element(),
                RowKind::Agent(text) => div()
                    .my(px(space::S8))
                    .text_size(px(font::LABEL))
                    .line_height(px(21.))
                    .child(text.clone())
                    .into_any_element(),
                RowKind::System(text) => div()
                    .my(px(space::S6))
                    .text_size(px(11.5))
                    .text_color(rgb(RED))
                    .child(verify_text(text.clone()))
                    .into_any_element(),
                RowKind::Tool {
                    call: _,
                    label,
                    status,
                } => h_flex()
                    .gap(px(space::S5))
                    .py(px(space::S2))
                    .text_size(px(11.5))
                    .text_color(rgb(MUTED))
                    .child("▸")
                    .child(label.clone())
                    .child(format!("· {status}"))
                    .into_any_element(),
                RowKind::Verify {
                    name,
                    status,
                    duration,
                    ..
                } => h_flex()
                    .gap(px(space::S5))
                    .py(px(space::S2))
                    .text_size(px(11.5))
                    .text_color(verify_status(status).0)
                    .child(verify_status(status).1)
                    .child(name.clone())
                    .child(format!("· {duration}ms"))
                    .into_any_element(),
            });
        }
        if let Some(approval) = self
            .projection
            .approvals
            .iter()
            .find(|approval| Some(&approval.task) == self.selected_task.as_ref())
        {
            transcript = transcript.child(approval_card(approval, cx));
        }
        transcript = transcript.child(
            div()
                .mt(px(space::S12))
                .rounded(px(11.))
                .border(px(1.))
                .border_color(rgb(HAIRLINE))
                .bg(rgb(CANVAS))
                .child(
                    div().px(px(space::S10)).pt(px(space::S8)).child(
                        Textarea::new(&self.draft.prompt)
                            .appearance(false)
                            .bordered(false)
                            .h(px(48.)),
                    ),
                )
                .child(
                    h_flex()
                        .px(px(space::S8))
                        .pb(px(space::S7))
                        .justify_end()
                        .child(self.prompt_actions(cx)),
                ),
        );
        let mut panel = v_flex().flex_1().min_w_0().h_full();
        panel = panel.child(
            h_flex()
                .h(px(42.))
                .px(px(space::S16))
                .gap(px(space::S18))
                .border_b(px(1.))
                .border_color(rgb(HAIRLINE))
                .items_center()
                .child(tab_button("Diff", self.right_tab == 0, 0, cx))
                .child(tab_button("Verify", self.right_tab == 1, 1, cx))
                .child(tab_button("Shell", self.right_tab == 2, 2, cx))
                .child(tab_button("Terminal", self.right_tab == 3, 3, cx))
                .child(div().ml_auto())
                .child(
                    Button::new("checkpoint")
                        .outline()
                        .small()
                        .label("Checkpoint")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(task) = this.task() {
                                if let Err(error) = this.core.checkpoint(&task.id, false) {
                                    this.error = error.to_string();
                                }
                                this.reload(cx);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .rounded(px(7.))
                        .bg(rgb(0xECFDF5))
                        .px(px(space::S7))
                        .py(px(space::S3))
                        .text_size(px(10.5))
                        .text_color(rgb(GREEN))
                        .child(
                            task.as_ref()
                                .map(|task| {
                                    format!(
                                        ":{}",
                                        task.ports.values().next().copied().unwrap_or_default()
                                    )
                                })
                                .unwrap_or_default(),
                        ),
                ),
        );
        panel = match self.right_tab {
            0 => panel.child(self.diff_panel(cx)),
            1 => panel.child(self.verify_panel(cx)),
            2 => panel.child(self.shell_output()),
            _ => panel.child(self.terminal_panel(cx)),
        };
        h_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .items_stretch()
            .child(transcript)
            .child(panel)
    }

    fn diff_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lines = self
            .draft
            .commit_preview
            .as_ref()
            .map(|(_, lines)| lines.clone())
            .unwrap_or_else(|| self.diff_lines.clone());
        let count = lines.len();
        v_flex()
            .flex_1()
            .min_h_0()
            .when(self.task().is_some_and(|task| task.managed), |panel| {
                panel.child(
                    h_flex()
                        .p(px(space::S8))
                        .gap(px(space::S6))
                        .items_center()
                        .when_some(self.draft.commit_preview.as_ref(), |row, (preview, _)| {
                            let key = preview.task.clone();
                            row.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.draft.commit_message).h(px(30.))),
                            )
                            .child(
                                Button::new("cancel-commit")
                                    .small()
                                    .outline()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.draft.commit_preview = None;
                                        this.diff_seq = -1;
                                        this.reload(cx);
                                    })),
                            )
                            .child(
                                Button::new("confirm-commit")
                                    .small()
                                    .primary()
                                    .label("确认本地提交")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let Some((preview, _)) = &this.draft.commit_preview else {
                                            return;
                                        };
                                        if this.selected_task.as_ref() != Some(&key)
                                            || preview.task != key
                                        {
                                            return;
                                        }
                                        let message =
                                            this.draft.commit_message.read(cx).value().to_string();
                                        match this.core.commit(preview, &message) {
                                            Ok(_) => {
                                                this.draft
                                                    .commit_message
                                                    .update(cx, |state, cx| {
                                                        state.set_value("", window, cx)
                                                    });
                                                this.error.clear();
                                            }
                                            Err(error) => this.error = format!("{error:#}"),
                                        }
                                        this.draft.commit_preview = None;
                                        this.diff_seq = -1;
                                        this.reload(cx);
                                    })),
                            )
                        })
                        .when(self.draft.commit_preview.is_none(), |row| {
                            row.child(
                                div()
                                    .flex_1()
                                    .text_size(px(11.5))
                                    .text_color(rgb(SECONDARY))
                                    .child("仅提交到当前任务分支"),
                            )
                            .child(
                                Button::new("preview-commit")
                                    .small()
                                    .outline()
                                    .label("预览全部未提交变更")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let Some(task) = this.task() else { return };
                                        match this.core.preview_commit(&task.id) {
                                            Ok(preview) => {
                                                let lines = parse_diff(&preview.diff).into();
                                                this.draft.commit_preview = Some((preview, lines));
                                                this.error.clear();
                                            }
                                            Err(error) => this.error = format!("{error:#}"),
                                        }
                                        cx.notify();
                                    })),
                            )
                        }),
                )
            })
            .child(
                div().flex_1().min_h_0().size_full().child(
                    uniform_list(
                        "diff-lines",
                        count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|index| {
                                    let line = &lines[index];
                                    let selected = this.draft.selected_line.as_ref()
                                        == Some(&(
                                            line.path.clone(),
                                            line.new.or(line.old).unwrap_or(0),
                                        ));
                                    h_flex()
                                        .h(px(20.))
                                        .w_full()
                                        .font_family("Cascadia Code")
                                        .text_size(px(11.5))
                                        .bg(if selected {
                                            rgb(0xFFF4DD)
                                        } else if line.kind == '+' {
                                            rgb(0xF0FDF4)
                                        } else if line.kind == '-' {
                                            rgb(0xFFF1F2)
                                        } else {
                                            rgb(CANVAS)
                                        })
                                        .child(
                                            div()
                                                .w(px(44.))
                                                .pr(px(space::S8))
                                                .text_right()
                                                .text_color(rgb(MUTED))
                                                .child(
                                                    line.old
                                                        .map(|n| n.to_string())
                                                        .unwrap_or_default(),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .w(px(44.))
                                                .pr(px(space::S8))
                                                .text_right()
                                                .text_color(rgb(MUTED))
                                                .child(
                                                    line.new
                                                        .map(|n| n.to_string())
                                                        .unwrap_or_default(),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .truncate()
                                                .text_color(if line.kind == '+' {
                                                    rgb(0x166534)
                                                } else if line.kind == '-' {
                                                    rgb(0x9F1239)
                                                } else {
                                                    rgb(INK)
                                                })
                                                .child(line.text.clone()),
                                        )
                                        .id(("line", index))
                                        .cursor_pointer()
                                        .on_click({
                                            let path = line.path.clone();
                                            let number = line.new.or(line.old).unwrap_or(0);
                                            cx.listener(move |this, _, _, cx| {
                                                this.draft.selected_line =
                                                    Some((path.clone(), number));
                                                cx.notify();
                                            })
                                        })
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .h_full(),
                ),
            )
            .child(
                v_flex()
                    .border_t(px(1.))
                    .border_color(rgb(HAIRLINE))
                    .p(px(space::S12))
                    .gap(px(space::S7))
                    .child(
                        h_flex()
                            .gap(px(space::S8))
                            .items_center()
                            .child(
                                div().text_size(px(11.)).text_color(rgb(MUTED)).child(
                                    self.draft
                                        .selected_line
                                        .as_ref()
                                        .map(|(path, line)| format!("{path}:{line}"))
                                        .unwrap_or_else(|| "选择一行添加批注".into()),
                                ),
                            )
                            .child(
                                div()
                                    .ml_auto()
                                    .w(px(320.))
                                    .child(Input::new(&self.draft.comment).h(px(30.))),
                            ),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(px(space::S8))
                            .child(
                                Button::new("add-comment")
                                    .outline()
                                    .small()
                                    .label("添加批注")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_comment(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("send-comments")
                                    .primary()
                                    .small()
                                    .label(if self.draft.comments.is_empty() {
                                        "发送给 Agent".into()
                                    } else {
                                        format!(
                                            "{} 条审查意见 · 发送给 Agent",
                                            self.draft.comments.len()
                                        )
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| this.send_comments(cx))),
                            ),
                    ),
            )
    }

    fn shell_output(&self) -> impl IntoElement {
        let mut output = v_flex()
            .id("shell-log")
            .flex_1()
            .overflow_y_scroll()
            .p(px(space::S16))
            .gap(px(space::S8))
            .text_size(px(font::META))
            .text_color(rgb(SECONDARY))
            .child("验收命令输出 · 只读");
        for row in self.rows() {
            if let RowKind::Verify { name, log, .. } = &row.kind {
                if !log.is_empty() {
                    output = output
                        .child(div().text_color(rgb(INK)).child(name.clone()))
                        .child(div().font_family("Cascadia Code").child(log.clone()));
                }
            }
        }
        output
    }

    fn terminal_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.task().is_some_and(|task| task.terminal_open);
        let mut panel = v_flex()
            .flex_1()
            .min_h_0()
            .p(px(space::S16))
            .gap(px(space::S8))
            .child(
                h_flex()
                    .gap(px(space::S8))
                    .items_center()
                    .child(
                        div()
                            .text_size(px(font::META))
                            .text_color(rgb(SECONDARY))
                            .child("任务终端 · Job Object 托管"),
                    )
                    .child(div().ml_auto())
                    .when(open, |row| {
                        row.child(
                            Button::new("terminal-ctrlc")
                                .outline()
                                .small()
                                .label("Ctrl+C")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(task) = this.task() {
                                        if let Err(error) = this
                                            .core
                                            .windows()
                                            .and_then(|core| core.terminal_write(&task.id, b"\x03"))
                                        {
                                            this.error = error.to_string();
                                        }
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("terminal-clear")
                                .outline()
                                .small()
                                .label("清屏")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(task) = this.task() {
                                        if let Err(error) = this.core.windows().and_then(|core| {
                                            core.terminal_write(&task.id, b"cls\r")
                                        }) {
                                            this.error = error.to_string();
                                        }
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("terminal-close")
                                .outline()
                                .small()
                                .label("关闭")
                                .on_click(cx.listener(|this, _, _, cx| this.terminal_close(cx))),
                        )
                    })
                    .when(!open, |row| {
                        row.child(
                            Button::new("terminal-open")
                                .primary()
                                .small()
                                .label("打开终端")
                                .on_click(cx.listener(|this, _, _, cx| this.terminal_open(cx))),
                        )
                    }),
            );
        if open {
            panel = panel
                .child(
                    div()
                        .id("terminal-screen")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .rounded(px(8.))
                        .bg(rgb(TITLEBAR))
                        .border(px(1.))
                        .border_color(rgb(HAIRLINE))
                        .p(px(space::S10))
                        .font_family("Cascadia Code")
                        .text_size(px(11.5))
                        .line_height(px(17.))
                        .text_color(rgb(INK))
                        .child(self.terminal_text.clone()),
                )
                .child(
                    h_flex()
                        .gap(px(space::S8))
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&self.draft.terminal).h(px(32.))),
                        )
                        .child(
                            Button::new("terminal-send")
                                .primary()
                                .small()
                                .label("发送")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.terminal_send(window, cx)
                                })),
                        ),
                );
        } else {
            panel = panel.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(font::META))
                    .text_color(rgb(MUTED))
                    .child("任务目录 · 随任务停止释放"),
            );
        }
        panel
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

    fn verify_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let steps = self
            .rows()
            .iter()
            .filter_map(|row| match &row.kind {
                RowKind::Verify {
                    run,
                    tier,
                    step,
                    files,
                    exit,
                    name,
                    status,
                    duration,
                    log,
                    hook,
                    optional,
                    ..
                } => Some(VerifyStep {
                    run: run.clone(),
                    tier: tier.clone(),
                    step: *step,
                    name: name.clone(),
                    status: status.clone(),
                    duration: *duration,
                    log: log.clone(),
                    files: files.clone(),
                    exit: *exit,
                    hook: *hook,
                    optional: *optional,
                }),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut runs = Vec::new();
        for step in steps.iter().rev() {
            if !runs.contains(&step.run) {
                runs.push(step.run.clone());
            }
        }
        let run = visible_verify_run(self.rows(), self.selected_run.as_deref()).unwrap_or_default();
        let mut current = steps
            .iter()
            .filter(|step| step.run == run)
            .cloned()
            .collect::<Vec<_>>();
        current.sort_by_key(|step| step.step);
        let running = self.task().is_some_and(|task| task.state == "VERIFYING")
            || current.iter().any(|step| step.status == "running");
        let mut panel = v_flex()
            .id("verify-scroll")
            .flex_1()
            .overflow_y_scroll()
            .p(px(space::S20))
            .gap(px(space::S14));
        panel = panel.child(
            h_flex()
                .gap(px(space::S8))
                .child(
                    Button::new("verify-fast")
                        .primary()
                        .small()
                        .label("快速验收")
                        .on_click(cx.listener(|this, _, _, cx| this.verify("fast", cx))),
                )
                .child(
                    Button::new("verify-full")
                        .outline()
                        .small()
                        .label("完整验收")
                        .on_click(cx.listener(|this, _, _, cx| this.verify("full", cx))),
                )
                .when(running, |this| {
                    this.child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(CYAN))
                            .child("运行中…"),
                    )
                }),
        );
        let filter = self
            .draft
            .filter
            .read(cx)
            .value()
            .to_string()
            .to_lowercase();
        let evidence_count: usize = current
            .iter()
            .filter_map(|step| {
                self.evidence_index
                    .get(&format!("{}:{}", step.run, step.step))
            })
            .map(Vec::len)
            .sum();
        panel = panel.child(
            h_flex()
                .items_center()
                .gap(px(space::S6))
                .child(
                    Button::new("run-picker")
                        .small()
                        .label(format!("轮次 {}", run.chars().take(8).collect::<String>()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_runs = !this.show_runs;
                            cx.notify();
                        })),
                )
                .when(self.show_runs, |this| {
                    this.children(runs.iter().filter(|picked| **picked != run).map(|picked| {
                        let id = picked.clone();
                        let label = id.chars().take(8).collect::<String>();
                        Button::new(format!("run-{id}"))
                            .small()
                            .label(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_run = Some(id.clone());
                                this.show_runs = false;
                                cx.notify();
                                this.reload(cx);
                            }))
                    }))
                })
                .when(evidence_count >= 8, |this| {
                    this.child(
                        div().flex_1().child(
                            Input::new(&self.draft.filter)
                                .id("evidence-filter")
                                .h(px(28.)),
                        ),
                    )
                }),
        );
        if current.is_empty() {
            panel = panel.child(
                div()
                    .py(px(space::S40))
                    .text_center()
                    .text_size(px(font::META))
                    .text_color(rgb(MUTED))
                    .child("尚未运行验收"),
            );
        }
        if !current.is_empty() {
            let (color, summary) = verify_summary(&current);
            let total = current.iter().map(|step| step.duration).sum::<u64>();
            let tier = current
                .last()
                .map(|step| step.tier.clone())
                .unwrap_or_default();
            let tint = if color == rgb(GREEN) {
                0xF2F8F5
            } else {
                0xFDF3F5
            };
            panel = panel.child(
                h_flex()
                    .items_center()
                    .gap(px(space::S8))
                    .rounded(px(9.))
                    .bg(rgb(tint))
                    .px(px(space::S12))
                    .py(px(space::S10))
                    .child(
                        div()
                            .text_size(px(font::META))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color)
                            .child(verify_text(summary)),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(MUTED))
                            .child(verify_text(format!("耗时 {}", format_duration(total)))),
                    )
                    .child(
                        div().ml_auto().child(
                            Button::new("verify-rerun")
                                .outline()
                                .small()
                                .label("重新运行")
                                .disabled(running)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.verify(&tier, cx)),
                                ),
                        ),
                    ),
            );
        }
        if let Some(preview) = &self.draft.evidence {
            panel = panel.child(
                Button::new("close-evidence")
                    .small()
                    .label("收起证据")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.draft.evidence = None;
                        cx.notify();
                    })),
            );
            panel = match preview {
                Preview::Picture(image) => panel.child(
                    div()
                        .id("evidence-picture")
                        .test_support()
                        .w_full()
                        .h(px(270.))
                        .flex_none()
                        .child(
                            img(image.clone())
                                .w_full()
                                .h_full()
                                .object_fit(ObjectFit::Contain),
                        ),
                ),
                Preview::Text(text) => panel.child(
                    div()
                        .id("evidence-text")
                        .test_support()
                        .max_h(px(280.))
                        .flex_none()
                        .overflow_y_scroll()
                        .text_size(px(font::META))
                        .child(verify_text(text.clone())),
                ),
                Preview::Markdown(text) => panel.child({
                    let height = (text.lines().count() as f32 * 22.0 + 24.0).clamp(120.0, 360.0);
                    div()
                        .id("evidence-markdown-scroll")
                        .w_full()
                        .h(px(height))
                        .flex_none()
                        .overflow_y_scroll()
                        .p(px(space::S8))
                        .test_support()
                        .child(markdown_view(text))
                }),
            };
        }
        let failed_step = current.iter().find(|step| {
            !step.hook && !step.optional && step.status != "passed" && step.exit.is_some()
        });
        if let Some(failed_step) = failed_step {
            if self.task().is_some_and(|task| task.state == "NEEDS_YOU") {
                let run = failed_step.run.clone();
                panel = panel.child(
                    Button::new("repair")
                        .small()
                        .outline()
                        .label("发送失败日志摘要给 Agent，修复并复验一次")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(task) = this.task() {
                                if let Err(error) = this.core.repair(&task.id, &run) {
                                    this.error = error.to_string();
                                }
                                cx.notify();
                            }
                        })),
                );
            }
        }
        for step in current.iter() {
            let (status_color, _) = verify_status(&step.status);
            let subtitle = verify_subtitle(step);
            let key = format!("{}:{}", step.run, step.step);
            let focus = self
                .evidence_focus
                .entry(key.clone())
                .or_insert_with(|| cx.focus_handle())
                .clone();
            let entries = self.evidence_index.get(&key);
            let index_error = self.evidence_errors.get(&key).cloned();
            panel = panel.child(
                v_flex()
                    .py(px(space::S10))
                    .border_b_1()
                    .border_color(rgb(HAIRLINE))
                    .gap(px(space::S6))
                    .child(
                        h_flex()
                            .items_start()
                            .gap(px(space::S8))
                            .child(
                                div()
                                    .text_size(px(font::META))
                                    .text_color(status_color)
                                    .child(verify_status(&step.status).1),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .gap(px(space::S2))
                                    .child(
                                        div()
                                            .text_size(px(font::LABEL))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(INK))
                                            .child(verify_text(step.name.clone())),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(rgb(MUTED))
                                            .child(verify_text(subtitle)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(MUTED))
                                    .child(verify_text(format_duration(step.duration))),
                            ),
                    )
                    .when_some(index_error, |card, error| {
                        card.child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(RED))
                                .child(verify_text(format!("证据索引读取失败：{error}"))),
                        )
                    })
                    .when_some(entries, |card, entries| {
                        let images = entries
                            .iter()
                            .filter(|entry| entry.kind == "image")
                            .filter(|entry| {
                                filter.is_empty() || entry.name.to_lowercase().contains(&filter)
                            })
                            .collect::<Vec<_>>();
                        let others = entries
                            .iter()
                            .filter(|entry| entry.kind != "image")
                            .filter(|entry| {
                                filter.is_empty() || entry.name.to_lowercase().contains(&filter)
                            })
                            .collect::<Vec<_>>();
                        let count =
                            |kind: &str| entries.iter().filter(|entry| entry.kind == kind).count();
                        let mut card = card.child(
                            h_flex()
                                .items_center()
                                .gap(px(space::S6))
                                .child(
                                    div()
                                        .text_size(px(font::META))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(INK))
                                        .child(verify_text(format!(
                                            "证据产物 ({})",
                                            entries.len()
                                        ))),
                                )
                                .child(evidence_chip(format!("图片 {}", count("image"))))
                                .child(evidence_chip(format!("报告 {}", count("report"))))
                                .child(evidence_chip(format!("日志 {}", count("log"))))
                                .child(evidence_chip("Console 报错 未采集"))
                                .child(evidence_chip("网络 404 未采集")),
                        );
                        if images.is_empty() && others.is_empty() {
                            card =
                                card.child(div().text_size(px(11.)).text_color(rgb(MUTED)).child(
                                    verify_text(if entries.is_empty() {
                                        "暂无附加证据"
                                    } else {
                                        "没有匹配的证据"
                                    }),
                                ));
                        }
                        if !images.is_empty() {
                            let names = images
                                .iter()
                                .map(|entry| entry.name.clone())
                                .collect::<Vec<_>>();
                            let run = step.run.clone();
                            let index_step = step.step;
                            let mut grid = h_flex()
                                .id(SharedString::from(format!("evidence-cards-{key}")))
                                .test_support()
                                .track_focus(&focus)
                                .flex_wrap()
                                .gap(px(space::S8))
                                .max_h(px(360.))
                                .overflow_y_scroll()
                                .tab_stop(true)
                                .on_key_down(cx.listener(
                                    move |this, event: &KeyDownEvent, window, cx| {
                                        if !window.is_window_active()
                                            || event.is_held
                                            || event.keystroke.modifiers.modified()
                                        {
                                            return;
                                        }
                                        let delta = match event.keystroke.key.as_str() {
                                            "up" => -1isize,
                                            "down" => 1,
                                            _ => return,
                                        };
                                        cx.stop_propagation();
                                        let current = this
                                            .evidence_pick
                                            .as_ref()
                                            .filter(|(picked_run, picked_step, _)| {
                                                picked_run == &run && *picked_step == index_step
                                            })
                                            .map(|(_, _, index)| *index)
                                            .unwrap_or(0);
                                        let next = (current as isize + delta)
                                            .rem_euclid(names.len() as isize)
                                            as usize;
                                        if let Err(error) = this.preview_evidence(
                                            &run,
                                            index_step,
                                            &names[next],
                                            cx,
                                        ) {
                                            this.error = error.to_string();
                                        }
                                        this.evidence_pick = Some((run.clone(), index_step, next));
                                        cx.notify();
                                    },
                                ));
                            for (index, entry) in images.iter().enumerate() {
                                let round = step.run.clone();
                                let index_step = step.step;
                                let name = entry.name.clone();
                                let card_focus = focus.clone();
                                let thumb =
                                    self.thumbs.get(&format!("{key}:{}", entry.name)).cloned();
                                let picture = if let Some(image) = thumb {
                                    img(image)
                                        .h(px(96.))
                                        .w_full()
                                        .object_fit(ObjectFit::Contain)
                                        .into_any_element()
                                } else {
                                    div()
                                        .h(px(96.))
                                        .w_full()
                                        .rounded(px(5.))
                                        .bg(rgb(SUBTLE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(10.))
                                        .text_color(rgb(MUTED))
                                        .child(verify_text("点击加载截图"))
                                        .into_any_element()
                                };
                                grid = grid.child(
                                    div()
                                        .w(px(176.))
                                        .flex_grow(1.)
                                        .gap(px(space::S4))
                                        .rounded(px(8.))
                                        .border(px(1.))
                                        .border_color(rgb(HAIRLINE))
                                        .p(px(space::S6))
                                        .child(picture)
                                        .child(
                                            Button::new(format!(
                                                "evidence-card-{}-{}-{}",
                                                step.run, step.step, index
                                            ))
                                            .small()
                                            .label(name.clone())
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if let Err(error) = this
                                                    .preview_evidence(&round, index_step, &name, cx)
                                                {
                                                    this.error = error.to_string();
                                                }
                                                this.evidence_pick =
                                                    Some((round.clone(), index_step, index));
                                                window.focus(&card_focus, cx);
                                                cx.notify();
                                            })),
                                        ),
                                );
                            }
                            card = card.child(
                                grid.child(
                                    div()
                                        .w_full()
                                        .text_size(px(10.))
                                        .text_color(rgb(MUTED))
                                        .child("聚焦截图卡片后按上下键切换"),
                                ),
                            );
                        }
                        for entry in others {
                            let round = step.run.clone();
                            let index_step = step.step;
                            let name = entry.name.clone();
                            let html = matches!(
                                name.to_lowercase().rsplit('.').next(),
                                Some("htm" | "html")
                            );
                            let label = if html {
                                format!("外部浏览器打开（仅限可信页面） · {name}")
                            } else {
                                name.clone()
                            };
                            card = card.child(
                                Button::new(format!(
                                    "evidence-{}-{}-{}",
                                    step.run, step.step, name
                                ))
                                .small()
                                .label(label)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Err(error) =
                                            this.preview_evidence(&round, index_step, &name, cx)
                                        {
                                            this.error = error.to_string();
                                        }
                                        cx.notify();
                                    },
                                )),
                            );
                        }
                        card
                    })
                    .when(entries.is_none(), |card| {
                        card.children(step.files.iter().enumerate().map(|(index, path)| {
                            let round = step.run.clone();
                            let index_step = step.step;
                            let path = path.clone();
                            Button::new(format!("evidence-{}-{}-{}", step.run, step.step, index))
                                .small()
                                .label(path.clone())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Err(error) =
                                        this.preview_evidence(&round, index_step, &path, cx)
                                    {
                                        this.error = error.to_string();
                                    }
                                    cx.notify();
                                }))
                        }))
                    })
                    .when(!step.log.is_empty(), |card| {
                        card.child(
                            div()
                                .id(SharedString::from(format!(
                                    "verify-log-{}-{}",
                                    step.run, step.step
                                )))
                                .max_h(px(160.))
                                .overflow_y_scroll()
                                .rounded(px(6.))
                                .bg(rgb(TITLEBAR))
                                .p(px(space::S8))
                                .font_family("Cascadia Code")
                                .text_size(px(10.5))
                                .text_color(rgb(SECONDARY))
                                .child(step.log.clone()),
                        )
                    }),
            );
        }
        panel
    }

    fn engine_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut picker = v_flex().gap(px(space::S6)).child(
            div()
                .text_size(px(11.))
                .text_color(rgb(MUTED))
                .child("引擎"),
        );
        for engine in &self.engines {
            let id = engine.id.clone();
            let selected = self.selected_engine == id;
            let probe_id = id.clone();
            picker = picker.child(
                h_flex()
                    .gap(px(space::S6))
                    .items_center()
                    .child(
                        Button::new(format!("engine-{id}"))
                            .outline()
                            .small()
                            .label(engine.name.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_engine = id.clone();
                                cx.notify();
                            })),
                    )
                    .when(selected, |row| {
                        row.child(div().text_size(px(11.)).text_color(rgb(GREEN)).child("✓"))
                    })
                    .when(engine.status != "verified", |row| {
                        row.child(
                            Button::new(format!("probe-{probe_id}"))
                                .outline()
                                .small()
                                .label("探针")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.probe_engine(probe_id.clone(), cx)
                                })),
                        )
                    }),
            );
        }
        picker
            .child(
                h_flex()
                    .gap(px(space::S6))
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.engine_name).h(px(30.))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.engine_command).h(px(30.))),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(space::S6))
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.engine_args).h(px(30.))),
                    )
                    .child(
                        Button::new("register-engine")
                            .outline()
                            .small()
                            .label("注册")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_engine(window, cx)),
                            ),
                    ),
            )
    }

    fn mcp_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut picker = v_flex().gap(px(space::S6)).child(
            div()
                .text_size(px(11.))
                .text_color(rgb(MUTED))
                .child("MCP · 按仓库启用"),
        );
        for template in &self.templates {
            let preset = template.preset.clone();
            let label = if template.command.is_some() {
                format!("添加 {}", template.name)
            } else {
                format!("{} 未就绪", template.name)
            };
            picker = picker.child(
                h_flex().gap(px(space::S6)).items_center().child(
                    Button::new(format!("mcp-template-{preset}"))
                        .outline()
                        .small()
                        .label(label)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.add_mcp_template(&preset, cx)),
                        ),
                ),
            );
        }
        for server in &self.mcps {
            let id = server.id.clone();
            let probe_id = id.clone();
            picker = picker.child(
                h_flex()
                    .gap(px(space::S6))
                    .items_center()
                    .child(
                        v_flex().child(
                            div()
                                .text_size(px(11.5))
                                .child(format!("{} · {}", server.name, server.id)),
                        ),
                    )
                    .when(server.status != "verified", |row| {
                        row.child(
                            Button::new(format!("mcp-probe-{probe_id}"))
                                .outline()
                                .small()
                                .label("探针")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.probe_mcp(probe_id.clone(), cx)
                                })),
                        )
                    }),
            );
        }
        picker
    }

    fn palette(&self, cx: &mut Context<Self>) -> (&'static str, AnyElement) {
        if let Some(today) = &self.today {
            (
                "个人工作台",
                v_flex()
                    .gap(px(space::S10))
                    .child(
                        div()
                            .id("today-lines")
                            .max_h(px(360.))
                            .overflow_y_scroll()
                            .text_size(px(font::META))
                            .child(today.clone()),
                    )
                    .child(
                        Button::new("today-done")
                            .small()
                            .label("返回命令")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.today = None;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            )
        } else if let Some(editor) = &self.memory {
            let title = if editor.project {
                "项目记忆 · INDEX.md"
            } else {
                "个人记忆 · INDEX.md"
            };
            (
                title,
                v_flex()
                    .gap(px(space::S10))
                    .child(
                        div()
                            .text_size(px(font::META))
                            .text_color(rgb(SECONDARY))
                            .child("随消息发送索引 · 关闭不撤回已发送内容"),
                    )
                    .child(
                        Button::new("memory-switch")
                            .small()
                            .label(if editor.enabled {
                                "本会话已开启 · 点击关闭"
                            } else {
                                "本会话已关闭 · 点击开启"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(editor) = this.memory.as_mut() {
                                    match this.core.set_memory(&editor.task, !editor.enabled) {
                                        Ok(()) => editor.enabled = !editor.enabled,
                                        Err(error) => this.error = error.to_string(),
                                    }
                                    cx.notify();
                                }
                            })),
                    )
                    .child(Textarea::new(&editor.input).h(px(210.)))
                    .child(
                        h_flex()
                            .gap(px(space::S8))
                            .child(Button::new("memory-back").small().label("取消").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.memory = None;
                                    cx.notify();
                                }),
                            ))
                            .child(
                                Button::new("memory-save")
                                    .primary()
                                    .small()
                                    .label("保存 Markdown")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(editor) = &this.memory {
                                            let text = editor.input.read(cx).value().to_string();
                                            match this.core.save_memory(
                                                &editor.task,
                                                editor.project,
                                                &editor.original,
                                                &text,
                                            ) {
                                                Ok(()) => {
                                                    this.memory = None;
                                                    this.error.clear();
                                                }
                                                Err(error) => this.error = error.to_string(),
                                            }
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                    .into_any_element(),
            )
        } else {
            (
                "工作区命令",
                v_flex()
                    .gap(px(space::S8))
                    .child(
                        h_flex()
                            .gap(px(space::S6))
                            .flex_wrap()
                            .child(
                                Button::new("today")
                                    .small()
                                    .label("Today 与账本 · Ctrl+Shift+T")
                                    .on_click(cx.listener(|this, _, _, cx| this.open_today(cx))),
                            )
                            .child(
                                Button::new("theme")
                                    .small()
                                    .label(if DARK.get() {
                                        "浅色 · Ctrl+Shift+D"
                                    } else {
                                        "深色 · Ctrl+Shift+D"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| this.theme(cx))),
                            ),
                    )
                    .when(self.task().is_some(), |panel| {
                        panel.child(
                            h_flex()
                                .gap(px(space::S6))
                                .flex_wrap()
                                .children(
                                    [(false, "个人记忆"), (true, "项目记忆")].into_iter().map(
                                        |(project, label)| {
                                            Button::new(label).small().label(label).on_click(
                                                cx.listener(move |this, _, window, cx| {
                                                    this.edit_memory(project, window, cx)
                                                }),
                                            )
                                        },
                                    ),
                                )
                                .children(
                                    [
                                        ("review", "AI 只读预审"),
                                        ("integrate", "临时集成检查"),
                                        ("deliver", "申请 Push + 草稿 PR/MR"),
                                    ]
                                    .into_iter()
                                    .map(|(action, label)| {
                                        Button::new(action).small().label(label).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if let Some(task) = this.task() {
                                                    this.show_commands = false;
                                                    this.screen = Screen::Vela;
                                                    if let Err(error) =
                                                        this.core.review_action(&task.id, action)
                                                    {
                                                        this.error = error.to_string();
                                                    }
                                                    cx.notify();
                                                }
                                            }),
                                        )
                                    }),
                                ),
                        )
                    })
                    .child(
                        h_flex()
                            .gap(px(space::S6))
                            .flex_wrap()
                            .child(Button::new("local").small().label("Windows 本地").on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.switch(String::new(), false, window, cx)
                                }),
                            ))
                            .child(
                                Button::new("wsl-scan")
                                    .small()
                                    .label(if self.connecting {
                                        "正在连接…"
                                    } else {
                                        "检测 WSL"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| this.list_distros(cx))),
                            )
                            .children(self.distros.iter().cloned().enumerate().map(
                                |(index, name)| {
                                    Button::new(("distro", index))
                                        .small()
                                        .label(format!("WSL · {name}"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.switch(name.clone(), false, window, cx)
                                        }))
                                },
                            )),
                    )
                    .child(div().text_size(px(11.5)).text_color(rgb(SECONDARY)).child(
                        self.desktop.as_ref().map_or_else(
                            || "托盘不可用，关闭窗口即退出。".into(),
                            |desktop| desktop.shortcuts(),
                        ),
                    ))
                    .child(
                        Button::new("toggle-sidebar")
                            .outline()
                            .label("切换侧栏 · Ctrl+B")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.command(DesktopAction::Sidebar, cx)
                            })),
                    )
                    .child(
                        Button::new("toggle-review")
                            .outline()
                            .label("切换审查区 · Ctrl+\\")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.command(DesktopAction::Review, cx)
                            })),
                    )
                    .child(
                        Button::new("dismiss-commands")
                            .small()
                            .label("关闭")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_commands = false;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            )
        }
    }

    fn overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.show_commands && !self.show_new_task && !self.show_repo {
            return None;
        }
        let (title, body) =
            if self.show_commands {
                self.palette(cx)
            } else if self.show_new_task {
                (
                    "新建任务",
                    v_flex()
                        .gap(px(space::S12))
                        .child(Input::new(&self.title).h(px(34.)))
                        .child(self.engine_picker(cx))
                        .child(self.mcp_picker(cx))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(MUTED))
                                .child("隔离 Worktree · 配置变更后需重新信任"),
                        )
                        .child(
                            h_flex()
                                .justify_end()
                                .gap(px(space::S8))
                                .child(
                                    Button::new("cancel-task")
                                        .outline()
                                        .small()
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_new_task = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("create-task")
                                        .primary()
                                        .small()
                                        .label("创建任务")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.create_task(window, cx)
                                        })),
                                ),
                        )
                        .into_any_element(),
                )
            } else {
                (
                    "添加 Git 仓库",
                    v_flex()
                        .gap(px(space::S12))
                        .child(Input::new(&self.path).h(px(34.)))
                        .child(
                            h_flex()
                                .justify_end()
                                .gap(px(space::S8))
                                .child(
                                    Button::new("cancel-repo")
                                        .outline()
                                        .small()
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_repo = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("add-repo-modal")
                                        .primary()
                                        .small()
                                        .label("添加")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.add_repo(window, cx)
                                        })),
                                ),
                        )
                        .into_any_element(),
                )
            };
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(rgba(0x00000033))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    v_flex()
                        .w(px(420.))
                        .rounded(px(12.))
                        .bg(rgb(CANVAS))
                        .border(px(1.))
                        .border_color(rgb(HAIRLINE))
                        .p(px(space::S18))
                        .gap(px(space::S12))
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(v_flex().max_h(px(560.)).child(body)),
                )
                .into_any_element(),
        )
    }
}

impl Render for VelaApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                        div()
                            .px(px(space::S14))
                            .py(px(space::S6))
                            .bg(rgb(0xFFF7F8))
                            .border_b(px(1.))
                            .border_color(rgb(0xF5C2CC))
                            .text_size(px(11.5))
                            .text_color(rgb(0xA61B3B))
                            .child(verify_text(
                                self.projection
                                    .retry
                                    .as_ref()
                                    .map_or(&self.error, |retry| &retry.error)
                                    .clone(),
                            ))
                            .when_some(self.missing_core.clone(), |bar, name| {
                                bar.child(
                                    Button::new("install-wsl-core")
                                        .small()
                                        .label(format!("安装核心并连接 {name}"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.switch(name.clone(), true, window, cx)
                                        })),
                                )
                            }),
                    )
                },
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .when(
                        !self.sidebar_collapsed && self.screen != Screen::Focus,
                        |this| this.child(self.sidebar(cx)),
                    )
                    .child(content),
            )
            .children(self.overlay(cx))
    }
}

fn window_button(icon: IconName, area: WindowControlArea) -> impl IntoElement {
    div()
        .w(px(46.))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .window_control_area(area)
        .hover(|style| style.bg(rgb(SUBTLE)))
        .child(
            Icon::new(icon)
                .with_size(px(14.))
                .text_color(rgb(SECONDARY)),
        )
}

fn segment(
    label: &'static str,
    active: bool,
    screen: Screen,
    cx: &mut Context<VelaApp>,
) -> impl IntoElement {
    div()
        .id(format!("segment-{label}"))
        .flex_1()
        .h(px(26.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(font::META))
        .cursor_pointer()
        .when(active, |this| {
            this.bg(rgb(CANVAS))
                .text_color(rgb(INK))
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!active, |this| this.text_color(rgb(SECONDARY)))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.screen = screen;
            this.sidebar_collapsed = false;
            this.reload(cx);
            cx.notify();
        }))
        .child(label)
}

fn tab_button(
    label: &'static str,
    active: bool,
    index: usize,
    cx: &mut Context<VelaApp>,
) -> impl IntoElement {
    div()
        .id(format!("tab-{label}"))
        .h_full()
        .flex()
        .items_center()
        .text_size(px(12.5))
        .cursor_pointer()
        .border_b(px(2.))
        .border_color(if active { rgb(INK) } else { rgba(0x00000000) })
        .text_color(if active { rgb(INK) } else { rgb(SECONDARY) })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.right_tab = index;
            this.diff_seq = -1;
            this.reload(cx);
            cx.notify();
        }))
        .child(label)
}

fn session_button(approval: &Approval, cx: &mut Context<VelaApp>) -> impl IntoElement {
    let request = approval.request.clone();
    Button::new(format!("allow-session-{request}"))
        .outline()
        .small()
        .label("本会话允许")
        .on_click(cx.listener(move |this, _, _, cx| this.decide(&request, "allow_session", cx)))
}

fn approval_keys(approval: &Approval, cx: &mut Context<VelaApp>) -> impl IntoElement {
    let request = approval.request.clone();
    div()
        .id(format!("approval-keys-{request}"))
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .px(px(space::S6))
        .rounded(px(5.))
        .text_size(px(11.))
        .text_color(rgb(SECONDARY))
        .focus(|style| style.bg(rgb(APPROVAL_BORDER)).text_color(rgb(INK)))
        .child("聚焦后 Enter 允许一次 · Esc 拒绝")
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            if !window.is_window_active()
                || event.is_held
                || event.keystroke.modifiers.modified()
                || this.show_commands
                || this.show_new_task
                || this.show_repo
            {
                return;
            }
            let choice = match event.keystroke.key.as_str() {
                "enter" => "allow_once",
                "escape" => "deny",
                _ => return,
            };
            cx.stop_propagation();
            this.decide(&request, choice, cx);
        }))
}

fn approval_card(approval: &Approval, cx: &mut Context<VelaApp>) -> impl IntoElement {
    v_flex()
        .my(px(space::S8))
        .rounded(px(12.))
        .border(px(1.))
        .border_color(rgb(APPROVAL_BORDER))
        .bg(rgb(APPROVAL_BG))
        .p(px(space::S14))
        .gap(px(space::S7))
        .child(
            h_flex()
                .gap(px(space::S6))
                .items_center()
                .text_size(px(font::META))
                .font_weight(FontWeight::SEMIBOLD)
                .child("需要你的批准")
                .child(approval_keys(approval, cx)),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(SECONDARY))
                .child(format!("{} · {}", approval.rule, approval.reason)),
        )
        .child(
            div()
                .rounded(px(6.))
                .bg(rgb(CANVAS))
                .px(px(space::S8))
                .py(px(space::S5))
                .text_size(px(11.))
                .child(approval.target.clone()),
        )
        .child(
            h_flex()
                .justify_end()
                .gap(px(space::S7))
                .child(
                    Button::new(format!("approval-deny-{}", approval.request))
                        .outline()
                        .small()
                        .label("拒绝")
                        .on_click(cx.listener({
                            let request = approval.request.clone();
                            move |this, _, _, cx| this.decide(&request, "deny", cx)
                        })),
                )
                .when(approval.session, |row| {
                    row.child(session_button(approval, cx))
                })
                .child(
                    Button::new(format!("approval-allow-{}", approval.request))
                        .primary()
                        .small()
                        .label("允许一次")
                        .on_click(cx.listener({
                            let request = approval.request.clone();
                            move |this, _, _, cx| this.decide(&request, "allow_once", cx)
                        })),
                ),
        )
}

fn sleep_button(task: &Task, cx: &mut Context<VelaApp>) -> impl IntoElement {
    let id = task.id.clone();
    let sleeping = task.slot.is_none();
    Button::new(format!("sleep-{id}"))
        .outline()
        .small()
        .label(if sleeping { "唤醒" } else { "休眠" })
        .on_click(cx.listener(move |this, _, _, cx| {
            let result = if sleeping {
                this.core.wake(&id)
            } else {
                this.core.sleep(&id)
            };
            match result {
                Ok(()) => this.error.clear(),
                Err(error) => this.error = error.to_string(),
            }
            this.reload(cx);
            cx.notify();
        }))
}

fn column(title: &'static str, tasks: Vec<Task>, cx: &mut Context<VelaApp>) -> impl IntoElement {
    let mut col = v_flex()
        .flex_1()
        .rounded(px(11.))
        .border(px(1.))
        .border_color(rgb(HAIRLINE))
        .p(px(space::S10))
        .gap(px(space::S8))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(SECONDARY))
                .child(format!("{title} ({})", tasks.len())),
        );
    for task in tasks {
        let id = task.id.clone();
        col = col.child(
            v_flex()
                .rounded(px(9.))
                .border(px(1.))
                .border_color(rgb(HAIRLINE))
                .bg(rgb(CANVAS))
                .p(px(space::S12))
                .gap(px(space::S7))
                .child(
                    h_flex()
                        .gap(px(space::S6))
                        .items_center()
                        .child(status_dot(
                            &task.state,
                            ElementId::Name(format!("task-branch-dot:{}", task.id).into()),
                        ))
                        .child(
                            div()
                                .text_size(px(font::LABEL))
                                .font_weight(FontWeight::MEDIUM)
                                .child(task.branch.clone()),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(SECONDARY))
                        .child(task.title.clone()),
                )
                .child(
                    h_flex()
                        .gap(px(space::S6))
                        .child(
                            div()
                                .rounded(px(5.))
                                .bg(rgb(SUBTLE))
                                .px(px(space::S6))
                                .py(px(space::S2))
                                .text_size(px(10.))
                                .text_color(rgb(SECONDARY))
                                .child(task.engine.clone()),
                        )
                        .child(div().ml_auto())
                        .when(
                            task.managed && !task.accepting_prompts && task.state != "VERIFYING",
                            |row| row.child(sleep_button(&task, cx)),
                        )
                        .child(
                            Button::new(format!("focus-{id}"))
                                .outline()
                                .small()
                                .label("审查 Diff")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_task(&id, Screen::Focus, window, cx)
                                })),
                        ),
                ),
        );
    }
    col
}

fn verify_word(status: &str) -> &'static str {
    match status {
        "passed" => "已通过",
        "running" => "运行中",
        "cancelled" => "已停止",
        "skipped" => "已跳过",
        "timeout" => "超时",
        _ => "失败",
    }
}

fn format_duration(ms: u64) -> String {
    if ms >= 1000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{ms}ms")
    }
}

fn verify_text(label: impl Into<SharedString>) -> impl IntoElement {
    let text = label.into();
    text.clone().test_text(text)
}

fn evidence_chip(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .rounded(px(5.))
        .bg(rgb(SUBTLE))
        .px(px(space::S6))
        .py(px(space::S3))
        .text_size(px(10.5))
        .text_color(rgb(SECONDARY))
        .child(verify_text(label))
}

fn verify_subtitle(step: &VerifyStep) -> String {
    let mut parts = vec![verify_word(&step.status).to_owned()];
    if let Some(code) = step.exit {
        parts.push(format!("退出码 {code}"));
    }
    if step.hook {
        parts.push("钩子".into());
    }
    if step.optional {
        parts.push("可选".into());
    }
    parts.push(format!("步骤 {}", step.step + 1));
    parts.join(" · ")
}

/// 汇总口径按 design.md D10：任一必选步骤未通过即失败；`optional` 失败不翻转结论。
fn verify_summary(steps: &[VerifyStep]) -> (Rgba, String) {
    if steps.iter().any(|step| step.status == "running") {
        return (rgb(CYAN), "运行中".to_owned());
    }
    let failed = steps
        .iter()
        .filter(|step| !step.optional && !matches!(step.status.as_str(), "passed" | "skipped"))
        .count();
    let skipped = steps.iter().filter(|step| step.status == "skipped").count();
    if failed > 0 {
        (rgb(RED), format!("验收失败 · {failed} 项未通过"))
    } else if skipped > 0 {
        (rgb(GREEN), format!("全部通过（含 {skipped} 项跳过）"))
    } else {
        (rgb(GREEN), "全部验收通过".to_owned())
    }
}

fn verify_status(status: &str) -> (Rgba, &'static str) {
    match status {
        "passed" => (rgb(GREEN), "✓"),
        "running" => (rgb(CYAN), "运行中"),
        "cancelled" => (rgb(SECONDARY), "已停止"),
        "skipped" => (rgb(SECONDARY), "已跳过"),
        "timeout" => (rgb(RED), "超时"),
        _ => (rgb(RED), "×"),
    }
}

fn status_color(state: &str) -> Rgba {
    rgb(match state {
        "WORKING" => BLUE,
        "NEEDS_YOU" => AMBER,
        "VERIFYING" => CYAN,
        "READY_FOR_REVIEW" => GREEN,
        _ => SLEEPING,
    })
}

/// 任务状态点。仅 `WORKING` 按 DESIGN.md §5 允许缓慢低幅呼吸，其余静态。
fn status_dot(state: &str, id: ElementId) -> AnyElement {
    let dot = || div().size(px(6.)).rounded_full().bg(status_color(state));
    if state == "WORKING" {
        dot()
            .with_animation(
                id,
                Animation::new(motion::BREATHE)
                    .with_easing(pulsating_between(0.45, 1.0))
                    .repeat_synced(),
                |el, alpha| el.opacity(alpha),
            )
            .into_any_element()
    } else {
        dot().into_any_element()
    }
}

fn relative_time(ms: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let minutes = (now - ms).max(0) / 60_000;
    if minutes < 1 {
        "刚刚".into()
    } else if minutes < 60 {
        format!("{minutes}m")
    } else if minutes < 1440 {
        format!("{}h", minutes / 60)
    } else {
        format!("{}d", minutes / 1440)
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
