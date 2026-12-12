use gpui_kit::assets::IconName;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    v_flex, Icon, Sizable as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use vela_core::{Approval, Core, Event, Repository, Task};

const INK: u32 = 0x1F1E1C;
const SECONDARY: u32 = 0x6B6862;
const MUTED: u32 = 0x9C9890;
const HAIRLINE: u32 = 0xE8E6E1;
const SIDEBAR: u32 = 0xF7F7F6;
const SUBTLE: u32 = 0xF2F1EE;
const APPROVAL_BG: u32 = 0xFDF8F0;
const APPROVAL_BORDER: u32 = 0xF2D9B1;
const AMBER: u32 = 0xD97706;
const BLUE: u32 = 0x4F46E5;
const GREEN: u32 = 0x059669;
const CYAN: u32 = 0x0891B2;
const RED: u32 = 0xE11D48;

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
    Agent(String),
    System(String),
    Tool {
        call: String,
        label: String,
        status: String,
    },
    Approval(Approval),
    Verify {
        name: String,
        status: String,
        duration: u64,
        log: String,
    },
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

pub struct VelaApp {
    core: Arc<Core>,
    screen: Screen,
    repos: Vec<Repository>,
    tasks: Vec<Task>,
    selected_repo: Option<String>,
    selected_task: Option<String>,
    rows: Vec<Row>,
    approvals: Vec<Approval>,
    diff: String,
    diff_lines: Vec<DiffLine>,
    diff_seq: i64,
    right_tab: usize,
    selected_line: Option<(String, u32)>,
    comments: Vec<Comment>,
    prompt: Entity<TextareaState>,
    title: Entity<InputState>,
    path: Entity<InputState>,
    comment: Entity<InputState>,
    show_new_task: bool,
    show_repo: bool,
    sidebar_collapsed: bool,
    error: String,
    trust_hash: String,
    trusted: bool,
    last_revision: u64,
    busy_verify: bool,
}

impl VelaApp {
    pub fn new(core: Arc<Core>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder("随便问 — @ 引用文件，/ 使用命令")
        });
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("任务标题"));
        let path = cx.new(|cx| InputState::new(window, cx).placeholder("C:\\Code\\project"));
        let comment = cx.new(|cx| InputState::new(window, cx).placeholder("对这个改动说明意见"));
        let mut this = Self {
            core,
            screen: Screen::Vela,
            repos: vec![],
            tasks: vec![],
            selected_repo: None,
            selected_task: None,
            rows: vec![],
            approvals: vec![],
            diff: String::new(),
            diff_lines: vec![],
            diff_seq: -1,
            right_tab: 0,
            selected_line: None,
            comments: vec![],
            prompt,
            title,
            path,
            comment,
            show_new_task: false,
            show_repo: false,
            sidebar_collapsed: false,
            error: String::new(),
            trust_hash: String::new(),
            trusted: false,
            last_revision: 0,
            busy_verify: false,
        };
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

    fn tick(&mut self, cx: &mut Context<Self>) {
        let revision = self.core.revision();
        if revision != self.last_revision {
            self.last_revision = revision;
            self.reload(cx);
            cx.notify();
        }
        if self.busy_verify && self.task().is_some_and(|task| task.state != "VERIFYING") {
            self.busy_verify = false;
            cx.notify();
        }
    }

    fn task(&self) -> Option<Task> {
        self.selected_task
            .as_ref()
            .and_then(|id| self.tasks.iter().find(|task| &task.id == id).cloned())
    }
    fn repo(&self, id: &str) -> Option<Repository> {
        self.repos.iter().find(|repo| repo.id == id).cloned()
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.repos = self.core.repositories().unwrap_or_default();
        self.tasks = self.core.tasks().unwrap_or_default();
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
            if let Ok((hash, trusted)) = self.core.preview(&repo) {
                self.trusted = hash == trusted;
                self.trust_hash = hash;
            }
        }
        self.approvals = vec![];
        for task in self.tasks.iter().filter(|task| task.state == "NEEDS_YOU") {
            if let Ok(events) = self.core.events(&task.id, 0) {
                if let Some(approval) = pending_approval(&task.id, &events) {
                    self.approvals.push(approval);
                }
            }
        }
        if let Some(task) = self.task() {
            if let Ok(events) = self.core.events(&task.id, 0) {
                self.rows = rows_from_events(&events);
                let seq = events.last().map(|event| event.seq).unwrap_or(0);
                if self.screen == Screen::Focus && self.right_tab == 0 && seq != self.diff_seq {
                    if let Ok(diff) = self.core.diff(&task.id) {
                        self.diff = diff;
                        self.diff_lines = parse_diff(&self.diff);
                        self.diff_seq = seq;
                    }
                }
            }
        } else {
            self.rows.clear();
            self.diff.clear();
            self.diff_lines.clear();
        }
        let _ = cx;
    }

    fn open_task(&mut self, id: &str, cx: &mut Context<Self>) {
        self.selected_task = Some(id.to_owned());
        self.screen = Screen::Vela;
        self.diff_seq = -1;
        self.reload(cx);
        cx.notify();
    }

    fn focus_task(&mut self, id: &str, cx: &mut Context<Self>) {
        self.selected_task = Some(id.to_owned());
        self.screen = Screen::Focus;
        self.sidebar_collapsed = true;
        self.diff_seq = -1;
        self.reload(cx);
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.prompt.read(cx).value().to_string();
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
                self.prompt
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.reload(cx);
            }
            Err(error) => self.error = error.to_string(),
        }
        cx.notify();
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
        match self.core.create(&repo, title, true) {
            Ok(id) => {
                self.title
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.show_new_task = false;
                self.selected_task = Some(id);
                self.screen = Screen::Agents;
                self.sidebar_collapsed = false;
                self.reload(cx);
            }
            Err(error) => self.error = error.to_string(),
        }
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
        self.busy_verify = true;
        let core = self.core.clone();
        let id = task.id.clone();
        let tier = tier.to_owned();
        std::thread::spawn(move || {
            let _ = vela_core::verify(core, id, tier);
        });
        cx.notify();
    }

    fn add_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, line)) = self.selected_line.clone() else {
            return;
        };
        let text = self.comment.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        self.comments.push(Comment {
            path,
            line,
            text: text.trim().into(),
        });
        self.comment
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    fn send_comments(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.task() else {
            return;
        };
        if self.comments.is_empty() {
            return;
        }
        let mut text = String::from("请处理以下审查意见：\n");
        for comment in &self.comments {
            text.push_str(&format!(
                "- {}:{} — {}\n",
                comment.path, comment.line, comment.text
            ));
        }
        match self.core.prompt(&task.id, &text) {
            Ok(()) => {
                self.comments.clear();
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
            .gap(px(8.))
            .pl(px(10.))
            .border_b(px(1.))
            .border_color(rgb(HAIRLINE))
            .bg(rgb(0xFAFAF9))
            .child(
                div()
                    .size(px(28.))
                    .rounded(px(7.))
                    .bg(rgb(INK))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(0xFFFFFF))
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
                div()
                    .w(px(250.))
                    .h(px(28.))
                    .rounded(px(8.))
                    .bg(rgb(SUBTLE))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(9.))
                    .child(
                        Icon::new(IconName::Search)
                            .with_size(px(13.))
                            .text_color(rgb(MUTED)),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child("搜索或命令"),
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
        let vela_active = self.screen != Screen::Agents;
        let agents_active = self.screen == Screen::Agents;
        let mut list = v_flex()
            .id("sidebar-list")
            .flex_1()
            .overflow_y_scroll()
            .px(px(8.))
            .gap(px(2.));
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
                    .gap(px(7.))
                    .px(px(7.))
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
                        .px(px(9.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when(active, |this| this.bg(rgb(0xECEAE6)))
                        .hover(|style| style.bg(rgb(SUBTLE)))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.open_task(&id, cx)))
                        .child(
                            div()
                                .size(px(6.))
                                .rounded_full()
                                .bg(status_color(&task.state)),
                        )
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
                    .px(px(12.))
                    .pt(px(14.))
                    .pb(px(10.))
                    .gap(px(10.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(13.))
                            .text_color(rgb(INK))
                            .child("Windows 本地")
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .with_size(px(13.))
                                    .text_color(rgb(SECONDARY)),
                            ),
                    )
                    .child(
                        h_flex()
                            .p(px(3.))
                            .rounded(px(9.))
                            .bg(rgb(0xECEAE6))
                            .gap(px(2.))
                            .child(segment("Vela", vela_active, Screen::Vela, cx))
                            .child(segment("Agents", agents_active, Screen::Agents, cx)),
                    ),
            )
            .child(list)
            .child(
                h_flex()
                    .h(px(34.))
                    .px(px(14.))
                    .border_t(px(1.))
                    .border_color(rgb(HAIRLINE))
                    .items_center()
                    .gap(px(7.))
                    .child(div().size(px(6.)).rounded_full().bg(rgb(GREEN)))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(MUTED))
                            .child(format!("v{} · 已连接", vela_core::VERSION)),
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
            .px(px(24.))
            .child(
                div()
                    .size(px(58.))
                    .rounded(px(14.))
                    .bg(rgb(INK))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(0xFFFFFF))
                    .text_size(px(30.))
                    .child("∞"),
            )
            .child(
                div()
                    .mt(px(26.))
                    .text_size(px(32.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(INK))
                    .child("今天推进什么？"),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(13.5))
                    .text_color(rgb(SECONDARY))
                    .child("一个想法、一段报错或一份文档——剩下交给 Vela。"),
            )
            .child(
                div()
                    .mt(px(26.))
                    .w_full()
                    .max_w(px(640.))
                    .rounded(px(12.))
                    .border(px(1.))
                    .border_color(rgb(HAIRLINE))
                    .bg(rgb(0xFFFFFF))
                    .child(
                        div().px(px(14.)).pt(px(12.)).child(
                            Textarea::new(&self.prompt)
                                .appearance(false)
                                .bordered(false)
                                .h(px(72.)),
                        ),
                    )
                    .child(
                        h_flex()
                            .px(px(12.))
                            .pb(px(10.))
                            .items_center()
                            .gap(px(8.))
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
                        .mt(px(12.))
                        .w_full()
                        .max_w(px(640.))
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(9.))
                        .bg(rgb(APPROVAL_BG))
                        .border(px(1.))
                        .border_color(rgb(APPROVAL_BORDER))
                        .px(px(12.))
                        .py(px(8.))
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
                        .mt(px(14.))
                        .gap(px(8.))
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
            .px(px(28.))
            .py(px(22.));
        if self.rows.is_empty() {
            body = body.child(
                div()
                    .py(px(90.))
                    .text_center()
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child("任务已建立。给 Agent 一个明确目标。"),
            );
        }
        for row in &self.rows {
            body = body.child(match &row.kind {
                RowKind::User(text) => h_flex()
                    .justify_end()
                    .my(px(8.))
                    .child(
                        div()
                            .max_w(px(620.))
                            .rounded(px(12.))
                            .bg(rgb(SUBTLE))
                            .px(px(14.))
                            .py(px(10.))
                            .text_size(px(14.))
                            .line_height(px(23.))
                            .child(text.clone()),
                    )
                    .into_any_element(),
                RowKind::Agent(text) => h_flex()
                    .gap(px(10.))
                    .my(px(10.))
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
                            .text_size(px(14.))
                            .line_height(px(23.))
                            .child(text.clone()),
                    )
                    .into_any_element(),
                RowKind::System(text) => div()
                    .my(px(8.))
                    .rounded(px(8.))
                    .border(px(1.))
                    .border_color(rgb(0xF5C2CC))
                    .bg(rgb(0xFFF7F8))
                    .px(px(10.))
                    .py(px(7.))
                    .text_size(px(12.))
                    .text_color(rgb(0xA61B3B))
                    .child(text.clone())
                    .into_any_element(),
                RowKind::Tool {
                    call: _,
                    label,
                    status,
                } => h_flex()
                    .gap(px(6.))
                    .py(px(3.))
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child(Icon::new(IconName::ChevronRight).with_size(px(11.)))
                    .child(Icon::new(IconName::Wrench).with_size(px(11.)))
                    .child(label.clone())
                    .child(format!("· {status}"))
                    .into_any_element(),
                RowKind::Approval(approval) => approval_card(approval, cx).into_any_element(),
                RowKind::Verify {
                    name,
                    status,
                    duration,
                    log,
                } => div()
                    .my(px(6.))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(if status == "passed" {
                                rgb(GREEN)
                            } else {
                                rgb(RED)
                            })
                            .child(if status == "passed" { "✓" } else { "×" })
                            .child(name.clone())
                            .child(format!("· {duration}ms")),
                    )
                    .when(!log.is_empty() && status != "passed", |this| {
                        this.child(
                            div()
                                .mt(px(4.))
                                .rounded(px(6.))
                                .bg(rgb(0xFAFAF9))
                                .p(px(8.))
                                .text_size(px(11.))
                                .text_color(rgb(SECONDARY))
                                .child(log.clone()),
                        )
                    })
                    .into_any_element(),
            });
        }
        let pending = self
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
                        .px(px(28.))
                        .pb(px(6.))
                        .child(approval_card(&approval, cx)),
                )
            })
            .child(
                div().px(px(28.)).pb(px(18.)).pt(px(8.)).child(
                    div()
                        .w_full()
                        .max_w(px(760.))
                        .mx_auto()
                        .rounded(px(12.))
                        .border(px(1.))
                        .border_color(rgb(HAIRLINE))
                        .bg(rgb(0xFFFFFF))
                        .child(
                            div().px(px(12.)).pt(px(10.)).child(
                                Textarea::new(&self.prompt)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(54.)),
                            ),
                        )
                        .child(
                            h_flex()
                                .px(px(10.))
                                .pb(px(8.))
                                .items_center()
                                .gap(px(8.))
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
                                .child(
                                    Button::new("chat-send")
                                        .primary()
                                        .small()
                                        .icon(IconName::ArrowUp)
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.send(window, cx)
                                            }),
                                        ),
                                ),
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
        let mut body = v_flex()
            .id("agents-scroll")
            .flex_1()
            .overflow_y_scroll()
            .px(px(28.))
            .py(px(22.))
            .gap(px(16.));
        for approval in &self.approvals {
            if let Some(task) = self.tasks.iter().find(|task| task.id == approval.task) {
                body = body.child(
                    div()
                        .rounded(px(12.))
                        .border(px(1.))
                        .border_color(rgb(APPROVAL_BORDER))
                        .bg(rgb(APPROVAL_BG))
                        .p(px(16.))
                        .child(
                            h_flex()
                                .gap(px(7.))
                                .items_center()
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(AMBER))
                                .child("● NEEDS YOU · 1"),
                        )
                        .child(
                            div()
                                .mt(px(8.))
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
                                .mt(px(8.))
                                .rounded(px(7.))
                                .bg(rgb(0xFFFFFF))
                                .border(px(1.))
                                .border_color(rgb(APPROVAL_BORDER))
                                .px(px(9.))
                                .py(px(6.))
                                .text_size(px(11.5))
                                .child(format!("$ {}", approval.target)),
                        )
                        .child(
                            h_flex()
                                .mt(px(10.))
                                .gap(px(7.))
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
        body = body.child(
            h_flex()
                .gap(px(16.))
                .items_start()
                .child(column("WORKING", working, cx))
                .child(column("READY FOR REVIEW", review, cx)),
        );
        body
    }

    fn focus(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let task = self.task();
        let mut transcript = v_flex()
            .id("focus-scroll")
            .w(px(520.))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .px(px(24.))
            .py(px(18.))
            .border_r(px(1.))
            .border_color(rgb(HAIRLINE));
        for row in &self.rows {
            transcript = transcript.child(match &row.kind {
                RowKind::User(text) => h_flex()
                    .justify_end()
                    .my(px(7.))
                    .child(
                        div()
                            .max_w(px(440.))
                            .rounded(px(11.))
                            .bg(rgb(SUBTLE))
                            .px(px(12.))
                            .py(px(9.))
                            .text_size(px(13.))
                            .line_height(px(21.))
                            .child(text.clone()),
                    )
                    .into_any_element(),
                RowKind::Agent(text) => div()
                    .my(px(8.))
                    .text_size(px(13.))
                    .line_height(px(21.))
                    .child(text.clone())
                    .into_any_element(),
                RowKind::System(text) => div()
                    .my(px(6.))
                    .text_size(px(11.5))
                    .text_color(rgb(RED))
                    .child(text.clone())
                    .into_any_element(),
                RowKind::Tool {
                    call: _,
                    label,
                    status,
                } => h_flex()
                    .gap(px(5.))
                    .py(px(2.))
                    .text_size(px(11.5))
                    .text_color(rgb(MUTED))
                    .child("▸")
                    .child(label.clone())
                    .child(format!("· {status}"))
                    .into_any_element(),
                RowKind::Approval(approval) => approval_card(approval, cx).into_any_element(),
                RowKind::Verify {
                    name,
                    status,
                    duration,
                    log: _,
                } => h_flex()
                    .gap(px(5.))
                    .py(px(2.))
                    .text_size(px(11.5))
                    .text_color(if status == "passed" {
                        rgb(GREEN)
                    } else {
                        rgb(RED)
                    })
                    .child(if status == "passed" { "✓" } else { "×" })
                    .child(name.clone())
                    .child(format!("· {duration}ms"))
                    .into_any_element(),
            });
        }
        transcript = transcript.child(
            div()
                .mt(px(12.))
                .rounded(px(11.))
                .border(px(1.))
                .border_color(rgb(HAIRLINE))
                .bg(rgb(0xFFFFFF))
                .child(
                    div().px(px(10.)).pt(px(8.)).child(
                        Textarea::new(&self.prompt)
                            .appearance(false)
                            .bordered(false)
                            .h(px(48.)),
                    ),
                )
                .child(
                    h_flex().px(px(8.)).pb(px(7.)).justify_end().child(
                        Button::new("focus-send")
                            .primary()
                            .small()
                            .icon(IconName::ArrowUp)
                            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                    ),
                ),
        );
        let mut panel = v_flex().flex_1().min_w_0().h_full();
        panel = panel.child(
            h_flex()
                .h(px(42.))
                .px(px(16.))
                .gap(px(18.))
                .border_b(px(1.))
                .border_color(rgb(HAIRLINE))
                .items_center()
                .child(tab_button("Diff", self.right_tab == 0, 0, cx))
                .child(tab_button("Verify", self.right_tab == 1, 1, cx))
                .child(tab_button("Shell", self.right_tab == 2, 2, cx))
                .child(div().ml_auto())
                .child(
                    Button::new("checkpoint")
                        .outline()
                        .small()
                        .label("Checkpoint")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(task) = this.task() {
                                let _ = this.core.checkpoint(&task.id, false);
                                this.reload(cx);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .rounded(px(7.))
                        .bg(rgb(0xECFDF5))
                        .px(px(7.))
                        .py(px(3.))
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
            _ => panel.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child("Shell 面板仅展示任务内的只读命令输出。"),
            ),
        };
        h_flex()
            .flex_1()
            .min_h_0()
            .items_stretch()
            .child(transcript)
            .child(panel)
    }

    fn diff_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lines = self.diff_lines.clone();
        let count = lines.len();
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                div().flex_1().min_h_0().size_full().child(
                    uniform_list(
                        "diff-lines",
                        count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|index| {
                                    let line = &lines[index];
                                    let selected = this.selected_line.as_ref()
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
                                            rgb(0xFFFFFF)
                                        })
                                        .child(
                                            div()
                                                .w(px(44.))
                                                .pr(px(8.))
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
                                                .pr(px(8.))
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
                                                this.selected_line = Some((path.clone(), number));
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
                    .p(px(12.))
                    .gap(px(7.))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div().text_size(px(11.)).text_color(rgb(MUTED)).child(
                                    self.selected_line
                                        .as_ref()
                                        .map(|(path, line)| format!("{path}:{line}"))
                                        .unwrap_or_else(|| "选择一行添加批注".into()),
                                ),
                            )
                            .child(
                                div()
                                    .ml_auto()
                                    .w(px(320.))
                                    .child(Input::new(&self.comment).h(px(30.))),
                            ),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(px(8.))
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
                                    .label(if self.comments.is_empty() {
                                        "发送给 Agent".into()
                                    } else {
                                        format!("{} 条审查意见 · 发送给 Agent", self.comments.len())
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| this.send_comments(cx))),
                            ),
                    ),
            )
    }

    fn verify_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let results = self
            .rows
            .iter()
            .filter_map(|row| {
                if let RowKind::Verify {
                    name,
                    status,
                    duration,
                    log,
                } = &row.kind
                {
                    Some((name.clone(), status.clone(), *duration, log.clone()))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        let mut panel = v_flex()
            .id("verify-scroll")
            .flex_1()
            .overflow_y_scroll()
            .p(px(20.))
            .gap(px(10.));
        panel = panel.child(
            h_flex()
                .gap(px(8.))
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
                .when(self.busy_verify, |this| {
                    this.child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(CYAN))
                            .child("运行中…"),
                    )
                }),
        );
        if results.is_empty() {
            panel = panel.child(
                div()
                    .py(px(40.))
                    .text_center()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child("尚未运行验收。结果与证据只显示真实执行记录。"),
            );
        }
        for (name, status, duration, log) in results {
            panel = panel.child(
                v_flex()
                    .rounded(px(9.))
                    .border(px(1.))
                    .border_color(rgb(HAIRLINE))
                    .p(px(12.))
                    .gap(px(5.))
                    .child(
                        h_flex()
                            .gap(px(7.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if status == "passed" {
                                rgb(GREEN)
                            } else if status == "failed" {
                                rgb(RED)
                            } else {
                                rgb(CYAN)
                            })
                            .child(if status == "passed" {
                                "✓"
                            } else if status == "failed" {
                                "×"
                            } else {
                                "◌"
                            })
                            .child(name)
                            .child(
                                div()
                                    .ml_auto()
                                    .text_size(px(11.))
                                    .text_color(rgb(MUTED))
                                    .child(format!("{duration}ms")),
                            ),
                    )
                    .when(!log.is_empty(), |this| {
                        this.child(
                            div()
                                .id("verify-log")
                                .max_h(px(160.))
                                .overflow_y_scroll()
                                .rounded(px(6.))
                                .bg(rgb(0xFAFAF9))
                                .p(px(8.))
                                .font_family("Cascadia Code")
                                .text_size(px(10.5))
                                .text_color(rgb(SECONDARY))
                                .child(log),
                        )
                    }),
            );
        }
        panel
    }

    fn overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.show_new_task && !self.show_repo {
            return None;
        }
        let (title, body) =
            if self.show_new_task {
                (
                    "新建任务",
                    v_flex()
                        .gap(px(12.))
                        .child(Input::new(&self.title).h(px(34.)))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(MUTED))
                                .child("将创建隔离 Worktree。配置变更后需重新信任。"),
                        )
                        .child(
                            h_flex()
                                .justify_end()
                                .gap(px(8.))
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
                        .gap(px(12.))
                        .child(Input::new(&self.path).h(px(34.)))
                        .child(
                            h_flex()
                                .justify_end()
                                .gap(px(8.))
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
                        .bg(rgb(0xFFFFFF))
                        .border(px(1.))
                        .border_color(rgb(HAIRLINE))
                        .p(px(18.))
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(body),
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
            .bg(rgb(0xFFFFFF))
            .text_color(rgb(INK))
            .font_family("Microsoft YaHei UI")
            .child(self.header(cx))
            .when(!self.error.is_empty(), |this| {
                this.child(
                    div()
                        .px(px(14.))
                        .py(px(6.))
                        .bg(rgb(0xFFF7F8))
                        .border_b(px(1.))
                        .border_color(rgb(0xF5C2CC))
                        .text_size(px(11.5))
                        .text_color(rgb(0xA61B3B))
                        .child(self.error.clone()),
                )
            })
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
        .text_size(px(12.))
        .cursor_pointer()
        .when(active, |this| {
            this.bg(rgb(0xFFFFFF))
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

fn approval_card(approval: &Approval, cx: &mut Context<VelaApp>) -> impl IntoElement {
    v_flex()
        .my(px(8.))
        .rounded(px(12.))
        .border(px(1.))
        .border_color(rgb(APPROVAL_BORDER))
        .bg(rgb(APPROVAL_BG))
        .p(px(14.))
        .gap(px(7.))
        .child(
            h_flex()
                .gap(px(6.))
                .items_center()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("需要你的批准"),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(SECONDARY))
                .child(approval.reason.clone()),
        )
        .child(
            div()
                .rounded(px(6.))
                .bg(rgb(0xFFFFFF))
                .px(px(8.))
                .py(px(5.))
                .text_size(px(11.))
                .child(approval.target.clone()),
        )
        .child(
            h_flex()
                .justify_end()
                .gap(px(7.))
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

fn column(title: &'static str, tasks: Vec<Task>, cx: &mut Context<VelaApp>) -> impl IntoElement {
    let mut col = v_flex()
        .flex_1()
        .rounded(px(11.))
        .border(px(1.))
        .border_color(rgb(HAIRLINE))
        .p(px(10.))
        .gap(px(8.))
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
                .bg(rgb(0xFFFFFF))
                .p(px(12.))
                .gap(px(7.))
                .child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(
                            div()
                                .size(px(6.))
                                .rounded_full()
                                .bg(status_color(&task.state)),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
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
                        .gap(px(6.))
                        .child(
                            div()
                                .rounded(px(5.))
                                .bg(rgb(SUBTLE))
                                .px(px(6.))
                                .py(px(2.))
                                .text_size(px(10.))
                                .text_color(rgb(SECONDARY))
                                .child(task.engine.clone()),
                        )
                        .child(div().ml_auto())
                        .child(
                            Button::new(format!("focus-{id}"))
                                .outline()
                                .small()
                                .label("审查 Diff")
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.focus_task(&id, cx)),
                                ),
                        ),
                ),
        );
    }
    col
}

fn status_color(state: &str) -> Rgba {
    rgb(match state {
        "WORKING" => BLUE,
        "NEEDS_YOU" => AMBER,
        "VERIFYING" => CYAN,
        "READY_FOR_REVIEW" => GREEN,
        _ => 0x8C8881,
    })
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

fn pending_approval(task: &str, events: &[Event]) -> Option<Approval> {
    let mut pending = None;
    for event in events {
        if event.kind == "permission.request" {
            pending = Some(Approval {
                task: task.into(),
                request: event.data["reqId"].as_str().unwrap_or_default().into(),
                target: event.data["target"].as_str().unwrap_or_default().into(),
                rule: event.data["ruleName"].as_str().unwrap_or_default().into(),
                reason: event.data["reason"].as_str().unwrap_or_default().into(),
                session: event.data["allowSessionOption"].as_bool().unwrap_or(false),
            });
        } else if event.kind == "permission.decision" {
            pending = None;
        }
    }
    pending
}

fn rows_from_events(events: &[Event]) -> Vec<Row> {
    let mut rows: Vec<Row> = vec![];
    for event in events {
        match event.kind.as_str() {
            "message.delta" => {
                let role = event.data["role"].as_str().unwrap_or("agent");
                let text = event.data["chunk"].as_str().unwrap_or_default().to_owned();
                if text.is_empty() {
                    continue;
                }
                if role == "agent" {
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
                    rows.push(Row {
                        kind: RowKind::User(text),
                    });
                } else {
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
            "permission.request" => rows.push(Row {
                kind: RowKind::Approval(Approval {
                    task: event.task.clone(),
                    request: event.data["reqId"].as_str().unwrap_or_default().into(),
                    target: event.data["target"].as_str().unwrap_or_default().into(),
                    rule: event.data["ruleName"].as_str().unwrap_or_default().into(),
                    reason: event.data["reason"].as_str().unwrap_or_default().into(),
                    session: event.data["allowSessionOption"].as_bool().unwrap_or(false),
                }),
            }),
            "permission.decision" => {
                let request = event.data["reqId"].as_str().unwrap_or_default();
                rows.retain(
                    |row| !matches!(&row.kind, RowKind::Approval(a) if a.request == request),
                );
            }
            "verify.result" => {
                let status = event.data["status"].as_str().unwrap_or("running");
                let name = event.data["stepName"].as_str().unwrap_or("验收").to_owned();
                let row = Row {
                    kind: RowKind::Verify {
                        name: name.clone(),
                        status: status.into(),
                        duration: event.data["durationMs"].as_u64().unwrap_or_default(),
                        log: event.data["logTail"].as_str().unwrap_or_default().into(),
                    },
                };
                if let Some(existing) = rows
                    .iter_mut()
                    .rev()
                    .find(|row| matches!(&row.kind, RowKind::Verify { name: n, .. } if n == &name))
                {
                    *existing = row;
                } else {
                    rows.push(row);
                }
            }
            _ => {}
        }
    }
    rows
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
