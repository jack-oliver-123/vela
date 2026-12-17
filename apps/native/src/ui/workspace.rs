use super::components::{
    approval_card, brand_mark, empty_state, format_duration, meta_pill, task_column,
    tool_disclosure_row, verify_status, verify_text,
};
use super::{RowKind, Screen, VelaApp};
use crate::theme::{
    accent_muted, elevation, focus_halo, font, is_reduce_motion, motion, radius, rgb,
    scroll_edge_bottom, scroll_edge_top, space, ACTIVE_SURFACE, AMBER, APPROVAL_BG,
    APPROVAL_BORDER, BLUE, CANVAS, GREEN, HAIRLINE, HAIRLINE_STRONG, INK, MUTED, RED_BORDER,
    RED_SOFT, RED_TEXT, SECONDARY, SLEEPING, SUBTLE, TITLEBAR,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, Textarea},
    v_flex, Icon, Sizable as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const COMPOSER_INNER_RADIUS: f32 = radius::concentric(radius::COMPOSER, space::S6);

impl VelaApp {
    /// 欢迎空态页（光学略微上偏居中，悬浮输入框 + 真实上下文胶囊 + 首次接入仓库引导）。
    pub(super) fn home(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let trust = if !self.trusted && self.selected_repo.is_some() {
            Some(self.trust_hash.clone())
        } else {
            None
        };
        let repo_label = self
            .selected_repo
            .as_deref()
            .and_then(|id| self.repo(id))
            .map(|repo| repo.name)
            .unwrap_or_else(|| "未选择仓库".into());
        let engine_label = self
            .engines
            .iter()
            .find(|engine| engine.id == self.selected_engine)
            .map(|engine| engine.name.clone())
            .unwrap_or_else(|| self.selected_engine.clone());

        let hero_stack = v_flex()
            .w_full()
            .max_w(px(680.))
            .items_center()
            .child(
                div()
                    .rounded(px(radius::COMPOSER))
                    .shadow(elevation::floating())
                    .child(brand_mark(52.)),
            )
            .child(
                div()
                    .mt(px(space::S22))
                    .text_size(px(font::HERO))
                    .line_height(relative(1.18))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK))
                    .child("今天推进什么？"),
            )
            .child(
                div()
                    .mt(px(space::S8))
                    .text_size(px(font::BODY))
                    .line_height(relative(1.65))
                    .text_color(rgb(SECONDARY))
                    .child("一个想法、一段报错或一份文档——剩下交给 Vela。"),
            )
            .child(
                v_flex()
                    .mt(px(space::S28))
                    .w_full()
                    .rounded(px(radius::COMPOSER))
                    .border(px(1.))
                    .border_color(rgb(HAIRLINE_STRONG))
                    .bg(rgb(CANVAS))
                    .shadow(elevation::floating())
                    .child(
                        div().px(px(space::S16)).pt(px(space::S14)).child(
                            Textarea::new(&self.draft.prompt)
                                .appearance(false)
                                .bordered(false)
                                .h(px(80.)),
                        ),
                    )
                    .child(
                        h_flex()
                            .px(px(space::S6))
                            .pb(px(space::S6))
                            .pt(px(space::S4))
                            .items_center()
                            .gap(px(space::S6))
                            .child(
                                h_flex()
                                    .id("home-repo-pill")
                                    .focusable()
                                    .tab_stop(true)
                                    .h(px(28.))
                                    .px(px(space::S10))
                                    .rounded(px(COMPOSER_INNER_RADIUS))
                                    .bg(rgb(SUBTLE))
                                    .items_center()
                                    .gap(px(space::S5))
                                    .cursor_pointer()
                                    .text_size(px(font::META))
                                    .text_color(rgb(SECONDARY))
                                    .hover(|style| {
                                        style.bg(rgb(ACTIVE_SURFACE)).text_color(rgb(INK))
                                    })
                                    .active(|style| {
                                        style.bg(rgb(HAIRLINE)).text_color(rgb(INK)).opacity(0.88)
                                    })
                                    .focus(|style| style.shadow(focus_halo()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.repos.len() > 1 {
                                            let idx = this
                                                .selected_repo
                                                .as_deref()
                                                .and_then(|id| {
                                                    this.repos.iter().position(|repo| repo.id == id)
                                                })
                                                .map(|i| (i + 1) % this.repos.len())
                                                .unwrap_or(0);
                                            this.selected_repo = Some(this.repos[idx].id.clone());
                                            this.reload(cx);
                                        } else {
                                            this.show_repo = true;
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        Icon::new(IconName::Folder)
                                            .with_size(px(12.))
                                            .text_color(rgb(MUTED)),
                                    )
                                    .child(repo_label),
                            )
                            .when(!engine_label.is_empty(), |bar| {
                                bar.child(
                                    h_flex()
                                        .id("home-engine-pill")
                                        .focusable()
                                        .tab_stop(true)
                                        .h(px(28.))
                                        .px(px(space::S10))
                                        .rounded(px(COMPOSER_INNER_RADIUS))
                                        .bg(rgb(SUBTLE))
                                        .items_center()
                                        .gap(px(space::S5))
                                        .cursor_pointer()
                                        .text_size(px(font::META))
                                        .text_color(rgb(SECONDARY))
                                        .hover(|style| {
                                            style.bg(rgb(ACTIVE_SURFACE)).text_color(rgb(INK))
                                        })
                                        .active(|style| {
                                            style
                                                .bg(rgb(HAIRLINE))
                                                .text_color(rgb(INK))
                                                .opacity(0.88)
                                        })
                                        .focus(|style| style.shadow(focus_halo()))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_new_task = true;
                                            cx.notify();
                                        }))
                                        .child(
                                            Icon::new(IconName::Cpu)
                                                .with_size(px(12.))
                                                .text_color(rgb(MUTED)),
                                        )
                                        .child(engine_label),
                                )
                            })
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
                        .items_center()
                        .gap(px(space::S10))
                        .rounded(px(radius::CARD))
                        .bg(rgb(APPROVAL_BG))
                        .border(px(1.))
                        .border_color(rgb(APPROVAL_BORDER))
                        .shadow(elevation::specular())
                        .px(px(space::S14))
                        .py(px(space::S10))
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .with_size(px(14.))
                                .text_color(accent_muted(AMBER)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(font::META))
                                .text_color(rgb(SECONDARY))
                                .child("仓库配置尚未信任，请先核对 .vela.yaml。"),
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
                    v_flex()
                        .mt(px(space::S16))
                        .w_full()
                        .rounded(px(radius::CARD))
                        .border(px(1.))
                        .border_color(rgb(HAIRLINE))
                        .bg(rgb(TITLEBAR))
                        .shadow(elevation::specular())
                        .p(px(space::S14))
                        .gap(px(space::S10))
                        .child(
                            h_flex()
                                .gap(px(space::S6))
                                .items_center()
                                .child(
                                    Icon::new(IconName::Folder)
                                        .with_size(px(14.))
                                        .text_color(rgb(SECONDARY)),
                                )
                                .child(
                                    div()
                                        .text_size(px(font::META))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(INK))
                                        .child("连接第一个本地 Git 仓库"),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap(px(space::S8))
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(Input::new(&self.path).h(px(32.))),
                                )
                                .child(
                                    Button::new("add-repo")
                                        .outline()
                                        .small()
                                        .label("添加 Git 仓库")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.add_repo(window, cx)
                                        })),
                                ),
                        ),
                )
            });

        let screen_gen = self.screen_anim_gen;
        let content: AnyElement = if screen_gen > 0 {
            hero_stack
                .with_animation(
                    ElementId::Name(format!("home-enter-{screen_gen}").into()),
                    motion::smooth_anim(),
                    |el, delta| {
                        let lift = if is_reduce_motion() {
                            0.0
                        } else {
                            (1.0 - delta) * space::S10
                        };
                        el.opacity((0.25 + 0.75 * delta).clamp(0.0, 1.0))
                            .mt(px(lift))
                    },
                )
                .into_any_element()
        } else {
            hero_stack.into_any_element()
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .items_center()
            .justify_center()
            .px(px(space::S24))
            .pb(px(space::S48))
            .child(content)
    }

    /// Vela 通用对话页（严格 780px 居中阅读泳道、无边框内联工具折叠、固定底部悬浮输入区）。
    pub(super) fn chat(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let task = self.task();
        let task_id = task
            .as_ref()
            .map(|item| item.id.clone())
            .unwrap_or_default();
        let branch = task
            .as_ref()
            .map(|item| item.branch.clone())
            .unwrap_or_default();
        let engine = task
            .as_ref()
            .map(|item| item.engine.clone())
            .unwrap_or_default();

        let mut lane = v_flex()
            .id("chat-lane")
            .test_support()
            .w_full()
            .max_w(px(780.))
            .mx_auto()
            .px(px(space::S24))
            .py(px(space::S24))
            .gap(px(space::S4));

        if self.rows().is_empty() {
            lane = lane.child(empty_state(
                IconName::Bot,
                "任务已建立",
                "给 Agent 一个明确目标，或点击顶栏「审查」查看 Diff 与验收。",
            ));
        }

        for row in self.rows() {
            lane = lane.child(match &row.kind {
                RowKind::User(text) | RowKind::Pending { label: text, .. } => h_flex()
                    .justify_end()
                    .my(px(space::S8))
                    .child(
                        div()
                            .max_w(px(580.))
                            .rounded(px(radius::COMPOSER))
                            .bg(rgb(SUBTLE))
                            .shadow(elevation::specular())
                            .px(px(space::S16))
                            .py(px(space::S10))
                            .text_size(px(font::BODY))
                            .line_height(relative(1.65))
                            .text_color(rgb(INK))
                            .child(text.clone()),
                    )
                    .into_any_element(),
                RowKind::Agent(text) => h_flex()
                    .gap(px(space::S12))
                    .my(px(space::S10))
                    .items_start()
                    .child(
                        div()
                            .mt(px(space::S2))
                            .size(px(24.))
                            .flex_shrink_0()
                            .rounded(px(radius::CHIP))
                            .bg(rgb(SUBTLE))
                            .border(px(1.))
                            .border_color(rgb(HAIRLINE))
                            .shadow(elevation::specular())
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(font::MICRO))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK))
                            .child("V"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(font::BODY))
                            .line_height(relative(1.65))
                            .text_color(rgb(INK))
                            .child(text.clone()),
                    )
                    .into_any_element(),
                RowKind::System(text) => div()
                    .my(px(space::S6))
                    .rounded(px(radius::CONTROL))
                    .border(px(1.))
                    .border_color(rgb(RED_BORDER))
                    .bg(rgb(RED_SOFT))
                    .px(px(space::S12))
                    .py(px(space::S8))
                    .text_size(px(font::META))
                    .line_height(relative(1.5))
                    .text_color(rgb(RED_TEXT))
                    .child(verify_text(text.clone()))
                    .into_any_element(),
                RowKind::Tool {
                    call,
                    label,
                    status,
                } => {
                    let key = if call.is_empty() {
                        format!("{label}:{status}")
                    } else {
                        call.clone()
                    };
                    tool_disclosure_row(call, label, status, self.is_tool_expanded(&key), false, cx)
                        .into_any_element()
                }
                RowKind::Verify {
                    name,
                    status,
                    duration,
                    log,
                    ..
                } => v_flex()
                    .pl(px(space::S32 + space::S4))
                    .my(px(space::S4))
                    .gap(px(space::S4))
                    .child(
                        h_flex()
                            .gap(px(space::S6))
                            .items_center()
                            .text_size(px(font::META))
                            .text_color(verify_status(status).0)
                            .child(verify_status(status).1)
                            .child(name.clone())
                            .child(
                                div()
                                    .font_family("Cascadia Code")
                                    .text_color(rgb(MUTED))
                                    .child(format!("· {}", format_duration(*duration))),
                            ),
                    )
                    .when(!log.is_empty() && status != "passed", |this| {
                        this.child(
                            div()
                                .rounded(px(radius::CONTROL))
                                .border(px(1.))
                                .border_color(rgb(HAIRLINE))
                                .bg(rgb(TITLEBAR))
                                .p(px(space::S10))
                                .font_family("Cascadia Code")
                                .text_size(px(font::MICRO))
                                .line_height(px(17.))
                                .text_color(rgb(SECONDARY))
                                .child(log.clone()),
                        )
                    })
                    .into_any_element(),
            });
        }

        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                v_flex()
                    .id("chat-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(lane),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(10.))
                    .bg(scroll_edge_top()),
            )
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(16.))
                    .bg(scroll_edge_bottom()),
            );

        let pending = self
            .projection
            .approvals
            .iter()
            .find(|approval| approval.task == task_id)
            .cloned();

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(body)
            .when_some(pending, |this, approval| {
                let req_id = approval.request.clone();
                this.child(
                    div().w_full().px(px(space::S24)).pb(px(space::S8)).child(
                        div()
                            .w_full()
                            .max_w(px(780.))
                            .mx_auto()
                            .child(approval_card(&approval, None, "approval-", cx))
                            .with_animation(
                                ElementId::Name(format!("chat-approval-{req_id}").into()),
                                motion::snappy_anim(),
                                |el, delta| {
                                    let lift = if is_reduce_motion() {
                                        0.0
                                    } else {
                                        (1.0 - delta) * space::S6
                                    };
                                    el.opacity((0.25 + 0.75 * delta).clamp(0.0, 1.0))
                                        .mt(px(lift))
                                },
                            ),
                    ),
                )
            })
            .child(
                div()
                    .w_full()
                    .px(px(space::S24))
                    .pb(px(space::S20))
                    .pt(px(space::S6))
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(780.))
                            .mx_auto()
                            .rounded(px(radius::COMPOSER))
                            .border(px(1.))
                            .border_color(rgb(HAIRLINE_STRONG))
                            .bg(rgb(CANVAS))
                            .shadow(elevation::floating())
                            .child(
                                div().px(px(space::S14)).pt(px(space::S12)).child(
                                    Textarea::new(&self.draft.prompt)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(56.)),
                                ),
                            )
                            .child(
                                h_flex()
                                    .px(px(space::S6))
                                    .pb(px(space::S6))
                                    .pt(px(space::S4))
                                    .items_center()
                                    .gap(px(space::S6))
                                    .when(!branch.is_empty(), |row| row.child(meta_pill(branch)))
                                    .when(!engine.is_empty(), |row| row.child(meta_pill(engine)))
                                    .child(div().ml_auto())
                                    .child(self.prompt_actions(cx)),
                            ),
                    ),
            )
    }

    /// Agents 一级总览（居中工作区 + 摘要计数 + 置顶 NEEDS YOU 原地审批 + 分栏任务看板）。
    pub(super) fn agents(&self, cx: &mut Context<Self>) -> impl IntoElement {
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

        let failed_needs_you: Vec<_> = self
            .tasks
            .iter()
            .filter(|task| {
                task.state == "NEEDS_YOU"
                    && !self
                        .projection
                        .approvals
                        .iter()
                        .any(|approval| approval.task == task.id)
            })
            .cloned()
            .collect();
        let needs_you_count = self.projection.approvals.len() + failed_needs_you.len();

        let mut container = v_flex()
            .w_full()
            .max_w(px(1120.))
            .mx_auto()
            .px(px(space::S28))
            .py(px(space::S24))
            .gap(px(space::S20))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(space::S10))
                    .flex_wrap()
                    .child(
                        div()
                            .text_size(px(font::TITLE))
                            .line_height(relative(1.35))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK))
                            .child("任务总览"),
                    )
                    .when(needs_you_count > 0, |row| {
                        row.child(
                            h_flex()
                                .rounded(px(radius::PILL))
                                .bg(rgb(APPROVAL_BG))
                                .border(px(1.))
                                .border_color(rgb(APPROVAL_BORDER))
                                .shadow(elevation::specular())
                                .px(px(space::S8))
                                .py(px(space::S3))
                                .gap(px(space::S5))
                                .items_center()
                                .child(div().size(px(6.)).rounded_full().bg(accent_muted(AMBER)))
                                .child(
                                    div()
                                        .text_size(px(font::MICRO))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(accent_muted(AMBER))
                                        .child(format!("待处理 {needs_you_count}")),
                                ),
                        )
                    })
                    .child(meta_pill(format!("进行中 {}", working.len())))
                    .child(meta_pill(format!("待审查 {}", review.len())))
                    .child(div().ml_auto())
                    .child(
                        Button::new("agents-new-task")
                            .outline()
                            .small()
                            .icon(IconName::Plus)
                            .label("新建任务")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_new_task = true;
                                cx.notify();
                            })),
                    ),
            );

        if needs_you_count > 0 {
            let mut needs_you_section = v_flex().gap(px(space::S10));
            for approval in &self.projection.approvals {
                if let Some(task) = self.tasks.iter().find(|task| task.id == approval.task) {
                    let headline = format!(
                        "{} / {}",
                        self.repo(&task.repo)
                            .map(|repo| repo.name)
                            .unwrap_or_default(),
                        task.branch
                    );
                    let req_id = approval.request.clone();
                    needs_you_section = needs_you_section.child(
                        div()
                            .child(approval_card(approval, Some(headline), "", cx))
                            .with_animation(
                                ElementId::Name(format!("agents-approval-{req_id}").into()),
                                motion::snappy_anim(),
                                |el, delta| {
                                    let lift = if is_reduce_motion() {
                                        0.0
                                    } else {
                                        (1.0 - delta) * space::S8
                                    };
                                    el.opacity((0.25 + 0.75 * delta).clamp(0.0, 1.0))
                                        .mt(px(lift))
                                },
                            ),
                    );
                }
            }

            for task in failed_needs_you {
                let id = task.id.clone();
                let card_id = task.id.clone();
                needs_you_section = needs_you_section.child(
                    h_flex()
                        .id(SharedString::from(format!("needs-you-failed-{card_id}")))
                        .gap(px(space::S12))
                        .p(px(space::S14))
                        .rounded(px(radius::CARD))
                        .border(px(1.))
                        .border_color(rgb(APPROVAL_BORDER))
                        .bg(rgb(APPROVAL_BG))
                        .shadow(elevation::specular())
                        .items_center()
                        .hover(|style| style.border_color(accent_muted(AMBER)))
                        .active(|style| style.bg(rgb(ACTIVE_SURFACE)))
                        .child(div().size(px(7.)).rounded_full().bg(accent_muted(AMBER)))
                        .child(
                            div()
                                .text_color(accent_muted(AMBER))
                                .text_size(px(font::META))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("NEEDS YOU"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(font::LABEL))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(INK))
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
                        )
                        .with_animation(
                            ElementId::Name(format!("agents-failed-{card_id}").into()),
                            motion::snappy_anim(),
                            |el, delta| {
                                let lift = if is_reduce_motion() {
                                    0.0
                                } else {
                                    (1.0 - delta) * space::S8
                                };
                                el.opacity((0.25 + 0.75 * delta).clamp(0.0, 1.0))
                                    .mt(px(lift))
                            },
                        ),
                );
            }
            container = container.child(needs_you_section);
        }

        container = container
            .child(
                h_flex()
                    .gap(px(space::S16))
                    .items_start()
                    .child(task_column(
                        "WORKING",
                        BLUE,
                        "暂无进行中任务",
                        working,
                        &self.repos,
                        cx,
                    ))
                    .child(task_column(
                        "READY FOR REVIEW",
                        GREEN,
                        "暂无待审查任务",
                        review,
                        &self.repos,
                        cx,
                    )),
            )
            .when(!sleeping.is_empty(), |body| {
                body.child(task_column(
                    "SLEEPING",
                    SLEEPING,
                    "暂无休眠任务",
                    sleeping,
                    &self.repos,
                    cx,
                ))
            });

        let screen_gen = self.screen_anim_gen;
        let board: AnyElement = if screen_gen > 0 {
            container
                .with_animation(
                    ElementId::Name(format!("agents-enter-{screen_gen}").into()),
                    motion::smooth_anim(),
                    |el, delta| {
                        let lift = if is_reduce_motion() {
                            0.0
                        } else {
                            (1.0 - delta) * space::S8
                        };
                        el.opacity((0.25 + 0.75 * delta).clamp(0.0, 1.0))
                            .mt(px(lift))
                    },
                )
                .into_any_element()
        } else {
            container.into_any_element()
        };

        div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                v_flex()
                    .id("agents-scroll")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(board),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(10.))
                    .bg(scroll_edge_top()),
            )
    }
}
