use super::components::{
    approval_card, empty_state, evidence_chip, format_duration, tab_button, tool_disclosure_row,
    verify_status, verify_subtitle, verify_summary, verify_text,
};
use super::{markdown_view, visible_verify_run, DiffLine, Preview, RowKind, VelaApp, VerifyStep};
use crate::theme::{
    elevation, focus_halo, font, is_reduce_motion, motion, radius, rgb, scroll_edge_bottom,
    scroll_edge_shadow_top, scroll_edge_top, space, ACTIVE_SURFACE, AMBER, CANVAS, CYAN, CYAN_BG,
    DIFF_ADD_BG, DIFF_DEL_BG, DIFF_DEL_TEXT, DIFF_HUNK_BG, DIFF_SELECTED_BG, GREEN, GREEN_BG,
    GREEN_BORDER, GREEN_SOFT, GREEN_TEXT, HAIRLINE, HAIRLINE_STRONG, INK, MUTED, RED, RED_BORDER,
    RED_SOFT, RED_TEXT, SECONDARY, SIDEBAR, SUBTLE, TITLEBAR,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, Textarea},
    v_flex, Disableable as _, Icon, Sizable as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;

/// 统计当前 Diff 中每个文件的增删行数，用于顶部文件摘要胶囊。
fn diff_file_stats(lines: &[DiffLine]) -> Vec<(String, usize, usize)> {
    let mut stats: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for line in lines {
        if line.path.is_empty() {
            continue;
        }
        let entry = stats.entry(line.path.clone()).or_default();
        if line.kind == '+' {
            entry.0 += 1;
        } else if line.kind == '-' {
            entry.1 += 1;
        }
    }
    stats
        .into_iter()
        .map(|(path, (add, del))| {
            let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
            (name, add, del)
        })
        .collect()
}

impl VelaApp {
    /// Agents 二级专注双栏（左侧 440px 固定底栏对话 + 右侧自适应 Diff / Verify / Shell / Terminal）。
    pub(super) fn focus(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let task = self.task();
        let port = task
            .as_ref()
            .and_then(|item| item.ports.values().next().copied())
            .filter(|value| *value > 0);

        let verify_indicator = {
            let latest_run = visible_verify_run(self.rows(), self.selected_run.as_deref());
            let steps: Vec<VerifyStep> = self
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
                    } if Some(run.as_str()) == latest_run => Some(VerifyStep {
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
                .collect();
            if steps.is_empty() {
                None
            } else {
                Some(verify_summary(&steps).0)
            }
        };

        let mut transcript_rows = v_flex()
            .id("focus-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(space::S20))
            .py(px(space::S16))
            .gap(px(space::S4));

        if self.rows().is_empty() {
            transcript_rows = transcript_rows.child(empty_state(
                IconName::Bot,
                "等待指令",
                "在下方输入目标，右侧将实时同步代码 Diff 与验收结果。",
            ));
        }

        for row in self.rows() {
            transcript_rows = transcript_rows.child(match &row.kind {
                RowKind::User(text) | RowKind::Pending { label: text, .. } => h_flex()
                    .justify_end()
                    .my(px(space::S6))
                    .child(
                        div()
                            .max_w(px(360.))
                            .rounded(px(radius::CARD))
                            .bg(rgb(SUBTLE))
                            .px(px(space::S12))
                            .py(px(space::S9))
                            .text_size(px(font::LABEL))
                            .line_height(px(21.))
                            .text_color(rgb(INK))
                            .child(text.clone()),
                    )
                    .into_any_element(),
                RowKind::Agent(text) => div()
                    .my(px(space::S8))
                    .text_size(px(font::LABEL))
                    .line_height(px(22.))
                    .text_color(rgb(INK))
                    .child(text.clone())
                    .into_any_element(),
                RowKind::System(text) => div()
                    .my(px(space::S6))
                    .rounded(px(radius::CONTROL))
                    .border(px(1.))
                    .border_color(rgb(RED_BORDER))
                    .bg(rgb(RED_SOFT))
                    .px(px(space::S10))
                    .py(px(space::S6))
                    .text_size(px(font::META))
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
                    tool_disclosure_row(call, label, status, self.is_tool_expanded(&key), true, cx)
                        .into_any_element()
                }
                RowKind::Verify {
                    name,
                    status,
                    duration,
                    ..
                } => h_flex()
                    .gap(px(space::S5))
                    .py(px(space::S2))
                    .items_center()
                    .text_size(px(font::META))
                    .text_color(verify_status(status).0)
                    .child(verify_status(status).1)
                    .child(name.clone())
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(format!("· {}", format_duration(*duration))),
                    )
                    .into_any_element(),
            });
        }

        let pending_approval = self
            .projection
            .approvals
            .iter()
            .find(|approval| Some(&approval.task) == self.selected_task.as_ref())
            .cloned();

        let transcript_area = div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(transcript_rows)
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

        let left_pane = v_flex()
            .w(px(440.))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .border_r(px(1.))
            .border_color(rgb(HAIRLINE))
            .bg(rgb(CANVAS))
            .child(transcript_area)
            .when_some(pending_approval, |pane, approval| {
                let req_id = approval.request.clone();
                pane.child(
                    div()
                        .px(px(space::S16))
                        .pb(px(space::S8))
                        .child(approval_card(&approval, None, "approval-", cx))
                        .with_animation(
                            ElementId::Name(format!("focus-approval-{req_id}").into()),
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
                )
            })
            .child(
                div()
                    .id("focus-composer")
                    .test_support()
                    .px(px(space::S16))
                    .pb(px(space::S14))
                    .pt(px(space::S6))
                    .child(
                        v_flex()
                            .rounded(px(radius::COMPOSER))
                            .border(px(1.))
                            .border_color(rgb(HAIRLINE_STRONG))
                            .bg(rgb(CANVAS))
                            .shadow(elevation::floating())
                            .child(
                                div().px(px(space::S12)).pt(px(space::S10)).child(
                                    Textarea::new(&self.draft.prompt)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(52.)),
                                ),
                            )
                            .child(
                                h_flex()
                                    .px(px(space::S6))
                                    .pb(px(space::S6))
                                    .pt(px(space::S4))
                                    .items_center()
                                    .justify_end()
                                    .child(self.prompt_actions(cx)),
                            ),
                    ),
            );

        let mut right_pane = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .bg(rgb(CANVAS));
        right_pane = right_pane.child(
            h_flex()
                .h(px(44.))
                .flex_shrink_0()
                .px(px(space::S18))
                .gap(px(space::S18))
                .border_b(px(1.))
                .border_color(rgb(HAIRLINE))
                .bg(rgb(TITLEBAR))
                .shadow(scroll_edge_shadow_top())
                .items_center()
                .child(tab_button("Diff", None, self.right_tab == 0, 0, cx))
                .child(tab_button(
                    "Verify",
                    verify_indicator,
                    self.right_tab == 1,
                    1,
                    cx,
                ))
                .child(tab_button("Shell", None, self.right_tab == 2, 2, cx))
                .child(tab_button("Terminal", None, self.right_tab == 3, 3, cx))
                .child(div().ml_auto())
                .when_some(port, |bar, port| {
                    bar.child(
                        h_flex()
                            .rounded(px(radius::CONTROL))
                            .bg(rgb(GREEN_BG))
                            .border(px(1.))
                            .border_color(rgb(GREEN_BORDER))
                            .shadow(elevation::specular())
                            .px(px(space::S8))
                            .py(px(space::S3))
                            .gap(px(space::S5))
                            .items_center()
                            .child(div().size(px(6.)).rounded_full().bg(rgb(GREEN)))
                            .child(
                                div()
                                    .font_family("Cascadia Code")
                                    .text_size(px(font::MICRO))
                                    .text_color(rgb(GREEN_TEXT))
                                    .child(format!(":{port}")),
                            ),
                    )
                })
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
                ),
        );

        let tab_body = v_flex().flex_1().min_h_0().child(match self.right_tab {
            0 => self.diff_panel(cx).into_any_element(),
            1 => self.verify_panel(cx).into_any_element(),
            2 => self.shell_output().into_any_element(),
            _ => self.terminal_panel(cx).into_any_element(),
        });
        let tab_gen = self.tab_anim_gen;
        let active_tab = self.right_tab;
        right_pane = right_pane.child(if tab_gen > 0 {
            tab_body
                .with_animation(
                    ElementId::Name(format!("focus-tab-{active_tab}-{tab_gen}").into()),
                    motion::smooth_anim(),
                    |el, delta| {
                        let lift = if is_reduce_motion() {
                            0.0
                        } else {
                            (1.0 - delta) * space::S6
                        };
                        el.opacity((0.25 + 0.75 * delta).clamp(0.0, 1.0))
                            .pt(px(lift))
                    },
                )
                .into_any_element()
        } else {
            tab_body.into_any_element()
        });

        h_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .items_stretch()
            .child(left_pane)
            .child(right_pane)
    }

    pub(super) fn diff_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lines = self
            .draft
            .commit_preview
            .as_ref()
            .map(|(_, lines)| lines.clone())
            .unwrap_or_else(|| self.diff_lines.clone());
        let count = lines.len();
        let files = diff_file_stats(&lines);

        v_flex()
            .flex_1()
            .min_h_0()
            .when(self.task().is_some_and(|task| task.managed), |panel| {
                panel.child(
                    h_flex()
                        .px(px(space::S16))
                        .py(px(space::S10))
                        .gap(px(space::S8))
                        .items_center()
                        .border_b(px(1.))
                        .border_color(rgb(HAIRLINE))
                        .bg(rgb(TITLEBAR))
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
                                    .text_size(px(font::META))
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
                                                let lines = super::parse_diff(&preview.diff).into();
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
            .when(!files.is_empty(), |panel| {
                panel.child(
                    h_flex()
                        .px(px(space::S16))
                        .py(px(space::S8))
                        .gap(px(space::S6))
                        .flex_wrap()
                        .border_b(px(1.))
                        .border_color(rgb(HAIRLINE))
                        .children(files.into_iter().take(12).enumerate().map(
                            |(idx, (name, add, del))| {
                                h_flex()
                                    .id(("diff-file-chip", idx))
                                    .rounded(px(radius::CONTROL))
                                    .border(px(1.))
                                    .border_color(rgb(HAIRLINE))
                                    .bg(rgb(CANVAS))
                                    .shadow(elevation::specular())
                                    .px(px(space::S8))
                                    .py(px(space::S3))
                                    .gap(px(space::S6))
                                    .items_center()
                                    .hover(|style| {
                                        style.border_color(rgb(HAIRLINE_STRONG)).bg(rgb(SUBTLE))
                                    })
                                    .active(|style| style.bg(rgb(ACTIVE_SURFACE)))
                                    .child(
                                        div()
                                            .text_size(px(font::META))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(INK))
                                            .child(name),
                                    )
                                    .when(add > 0, |chip| {
                                        chip.child(
                                            div()
                                                .font_family("Cascadia Code")
                                                .text_size(px(font::MICRO))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgb(GREEN_TEXT))
                                                .child(format!("+{add}")),
                                        )
                                    })
                                    .when(del > 0, |chip| {
                                        chip.child(
                                            div()
                                                .font_family("Cascadia Code")
                                                .text_size(px(font::MICRO))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgb(DIFF_DEL_TEXT))
                                                .child(format!("-{del}")),
                                        )
                                    })
                            },
                        )),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .size_full()
                    .child(if count == 0 {
                        empty_state(
                            IconName::FileText,
                            "暂无未提交改动",
                            "当前工作区干净；Agent 修改代码后会在此呈现行级 Diff。",
                        )
                        .into_any_element()
                    } else {
                        uniform_list(
                            "diff-lines",
                            count,
                            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                range
                                    .map(|index| {
                                        let line = &lines[index];
                                        let is_file_header = line.text.starts_with("diff --git ");
                                        let is_hunk = line.kind == '@';
                                        let is_meta =
                                            line.old.is_none() && line.new.is_none() && !is_hunk;
                                        let selected = this.draft.selected_line.as_ref()
                                            == Some(&(
                                                line.path.clone(),
                                                line.new.or(line.old).unwrap_or(0),
                                            ))
                                            && (line.old.is_some() || line.new.is_some());
                                        h_flex()
                                            .id(("line", index))
                                            .h(px(22.))
                                            .w_full()
                                            .items_center()
                                            .font_family("Cascadia Code")
                                            .text_size(px(font::META))
                                            .border_l(px(2.))
                                            .border_color(if selected {
                                                Hsla::from(rgb(AMBER))
                                            } else {
                                                transparent_black()
                                            })
                                            .bg(if selected {
                                                rgb(DIFF_SELECTED_BG)
                                            } else if is_file_header {
                                                rgb(DIFF_HUNK_BG)
                                            } else if is_hunk {
                                                rgb(CYAN_BG)
                                            } else if line.kind == '+' {
                                                rgb(DIFF_ADD_BG)
                                            } else if line.kind == '-' {
                                                rgb(DIFF_DEL_BG)
                                            } else {
                                                rgb(CANVAS)
                                            })
                                            .when(!selected && !is_file_header, |row| {
                                                row.hover(|style| style.bg(rgb(SUBTLE)))
                                                    .active(|style| style.bg(rgb(ACTIVE_SURFACE)))
                                            })
                                            .child(
                                                div()
                                                    .w(px(44.))
                                                    .flex_shrink_0()
                                                    .pr(px(space::S8))
                                                    .text_right()
                                                    .text_size(px(font::MICRO))
                                                    .text_color(if selected {
                                                        rgb(INK)
                                                    } else {
                                                        rgb(MUTED)
                                                    })
                                                    .child(
                                                        line.old
                                                            .map(|n| n.to_string())
                                                            .unwrap_or_default(),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .w(px(46.))
                                                    .flex_shrink_0()
                                                    .pr(px(space::S8))
                                                    .mr(px(space::S8))
                                                    .border_r(px(1.))
                                                    .border_color(rgb(HAIRLINE))
                                                    .text_right()
                                                    .text_size(px(font::MICRO))
                                                    .text_color(if selected {
                                                        rgb(INK)
                                                    } else {
                                                        rgb(MUTED)
                                                    })
                                                    .child(
                                                        line.new
                                                            .map(|n| n.to_string())
                                                            .unwrap_or_default(),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .pr(px(space::S12))
                                                    .when(is_file_header, |text| {
                                                        text.font_weight(FontWeight::SEMIBOLD)
                                                    })
                                                    .when(is_hunk, |text| {
                                                        text.font_weight(FontWeight::MEDIUM)
                                                    })
                                                    .text_color(if is_hunk {
                                                        rgb(CYAN)
                                                    } else if is_meta {
                                                        rgb(SECONDARY)
                                                    } else if line.kind == '+' {
                                                        rgb(GREEN_TEXT)
                                                    } else if line.kind == '-' {
                                                        rgb(DIFF_DEL_TEXT)
                                                    } else {
                                                        rgb(INK)
                                                    })
                                                    .child(line.text.clone()),
                                            )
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
                        .h_full()
                        .into_any_element()
                    })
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
                            .h(px(14.))
                            .bg(scroll_edge_bottom()),
                    )
                    .when(!self.draft.comments.is_empty(), |viewport| {
                        let count_label =
                            format!("{} 条审查意见 · 发送给 Agent", self.draft.comments.len());
                        viewport.child(
                            h_flex()
                                .absolute()
                                .bottom(px(space::S14))
                                .left_0()
                                .right_0()
                                .justify_center()
                                .child(
                                    h_flex()
                                        .id("send-comments")
                                        .test_support()
                                        .focusable()
                                        .tab_stop(true)
                                        .h(px(34.))
                                        .px(px(space::S16))
                                        .gap(px(space::S8))
                                        .items_center()
                                        .rounded(px(radius::PILL))
                                        .bg(rgb(INK))
                                        .text_color(rgb(CANVAS))
                                        .shadow(elevation::floating_ink())
                                        .cursor_pointer()
                                        .text_size(px(font::META))
                                        .font_weight(FontWeight::MEDIUM)
                                        .hover(|style| style.opacity(0.92))
                                        .active(|style| style.opacity(0.82))
                                        .focus(|style| style.shadow(focus_halo()))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.send_comments(cx)),
                                        )
                                        .child(
                                            Icon::new(IconName::ArrowUp)
                                                .with_size(px(13.))
                                                .text_color(rgb(CANVAS)),
                                        )
                                        .child(count_label),
                                )
                                .with_animation(
                                    "diff-review-pill",
                                    motion::snappy_anim(),
                                    |el, delta| {
                                        let offset = if is_reduce_motion() {
                                            space::S14
                                        } else {
                                            space::S14 - (1.0 - delta) * space::S14
                                        };
                                        el.bottom(px(offset))
                                            .opacity((0.2 + 0.8 * delta).clamp(0.0, 1.0))
                                    },
                                ),
                        )
                    }),
            )
            .child(
                v_flex()
                    .flex_shrink_0()
                    .border_t(px(1.))
                    .border_color(rgb(HAIRLINE))
                    .bg(rgb(TITLEBAR))
                    .px(px(space::S16))
                    .py(px(space::S12))
                    .gap(px(space::S8))
                    .when(!self.draft.comments.is_empty(), |tray| {
                        tray.child(
                            v_flex()
                                .id("staged-comments")
                                .gap(px(space::S4))
                                .max_h(px(108.))
                                .overflow_y_scroll()
                                .children(self.draft.comments.iter().enumerate().map(
                                    |(index, comment)| {
                                        h_flex()
                                            .rounded(px(radius::CONTROL))
                                            .border(px(1.))
                                            .border_color(rgb(HAIRLINE))
                                            .bg(rgb(CANVAS))
                                            .px(px(space::S10))
                                            .py(px(space::S5))
                                            .gap(px(space::S8))
                                            .items_center()
                                            .child(
                                                div()
                                                    .font_family("Cascadia Code")
                                                    .text_size(px(font::MICRO))
                                                    .text_color(rgb(SECONDARY))
                                                    .child(format!(
                                                        "{}:{}",
                                                        comment.path, comment.line
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(px(font::META))
                                                    .text_color(rgb(INK))
                                                    .child(comment.text.clone()),
                                            )
                                            .child(
                                                div()
                                                    .id(("remove-comment", index))
                                                    .size(px(20.))
                                                    .rounded(px(radius::CHIP))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .cursor_pointer()
                                                    .text_color(rgb(MUTED))
                                                    .hover(|style| {
                                                        style.bg(rgb(SUBTLE)).text_color(rgb(RED))
                                                    })
                                                    .active(|style| {
                                                        style
                                                            .bg(rgb(ACTIVE_SURFACE))
                                                            .text_color(rgb(RED))
                                                    })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if index < this.draft.comments.len() {
                                                            this.draft.comments.remove(index);
                                                            cx.notify();
                                                        }
                                                    }))
                                                    .child(
                                                        Icon::new(IconName::Close)
                                                            .with_size(px(11.)),
                                                    ),
                                            )
                                    },
                                )),
                        )
                    })
                    .child(
                        h_flex()
                            .gap(px(space::S8))
                            .items_center()
                            .child(
                                div()
                                    .rounded(px(radius::CHIP))
                                    .bg(rgb(SUBTLE))
                                    .px(px(space::S8))
                                    .py(px(space::S4))
                                    .font_family("Cascadia Code")
                                    .text_size(px(font::MICRO))
                                    .text_color(if self.draft.selected_line.is_some() {
                                        rgb(INK)
                                    } else {
                                        rgb(MUTED)
                                    })
                                    .child(
                                        self.draft
                                            .selected_line
                                            .as_ref()
                                            .map(|(path, line)| format!("{path}:{line}"))
                                            .unwrap_or_else(|| "点击代码行添加批注".into()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.draft.comment).h(px(30.))),
                            )
                            .child(
                                Button::new("add-comment")
                                    .outline()
                                    .small()
                                    .label("添加批注")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_comment(window, cx)
                                    })),
                            ),
                    ),
            )
    }

    pub(super) fn shell_output(&self) -> impl IntoElement {
        let mut logs = Vec::new();
        for row in self.rows() {
            if let RowKind::Verify { name, log, .. } = &row.kind {
                if !log.is_empty() {
                    logs.push((name.clone(), log.clone()));
                }
            }
        }
        let mut output = v_flex()
            .id("shell-log")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(space::S20))
            .gap(px(space::S12))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(space::S6))
                    .child(
                        Icon::new(IconName::SquareTerminal)
                            .with_size(px(14.))
                            .text_color(rgb(SECONDARY)),
                    )
                    .child(
                        div()
                            .text_size(px(font::META))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(SECONDARY))
                            .child("验收命令输出 · 只读"),
                    ),
            );
        if logs.is_empty() {
            return output.child(empty_state(
                IconName::SquareTerminal,
                "暂无验收输出",
                "运行快速验收或完整验收后，命令日志将自动汇总于此。",
            ));
        }
        for (name, log) in logs {
            output = output.child(
                v_flex()
                    .rounded(px(radius::CARD))
                    .border(px(1.))
                    .border_color(rgb(HAIRLINE))
                    .bg(rgb(TITLEBAR))
                    .shadow(elevation::specular())
                    .overflow_hidden()
                    .child(
                        div()
                            .px(px(space::S12))
                            .py(px(space::S7))
                            .border_b(px(1.))
                            .border_color(rgb(HAIRLINE))
                            .text_size(px(font::META))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(INK))
                            .child(name),
                    )
                    .child(
                        div()
                            .p(px(space::S12))
                            .font_family("Cascadia Code")
                            .text_size(px(font::META))
                            .line_height(px(18.))
                            .text_color(rgb(SECONDARY))
                            .child(log),
                    ),
            );
        }
        output
    }

    pub(super) fn terminal_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.task().is_some_and(|task| task.terminal_open);
        let mut panel = v_flex()
            .flex_1()
            .min_h_0()
            .p(px(space::S18))
            .gap(px(space::S10))
            .child(
                h_flex()
                    .gap(px(space::S8))
                    .items_center()
                    .child(
                        Icon::new(IconName::SquareTerminal)
                            .with_size(px(14.))
                            .text_color(rgb(SECONDARY)),
                    )
                    .child(
                        div()
                            .text_size(px(font::META))
                            .font_weight(FontWeight::MEDIUM)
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
                        .rounded(px(radius::CARD))
                        .bg(rgb(TITLEBAR))
                        .border(px(1.))
                        .border_color(rgb(HAIRLINE))
                        .shadow(elevation::specular())
                        .p(px(space::S12))
                        .font_family("Cascadia Code")
                        .text_size(px(font::META))
                        .line_height(px(18.))
                        .text_color(rgb(INK))
                        .child(self.terminal_text.clone()),
                )
                .child(
                    h_flex()
                        .gap(px(space::S8))
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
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
            panel = panel.child(empty_state(
                IconName::SquareTerminal,
                "终端未启动",
                "工作目录绑定当前任务 Worktree，随任务停止自动释放进程树。",
            ));
        }
        panel
    }

    pub(super) fn verify_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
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

        let mut panel = v_flex()
            .id("verify-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(space::S20))
            .gap(px(space::S14));

        // 统一顶栏：验收动作 + 轮次切换 + 过滤器
        panel = panel.child(
            h_flex()
                .gap(px(space::S8))
                .items_center()
                .flex_wrap()
                .child(
                    Button::new("verify-fast")
                        .primary()
                        .small()
                        .icon(IconName::Play)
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
                        h_flex()
                            .rounded(px(radius::PILL))
                            .bg(rgb(CYAN_BG))
                            .px(px(space::S8))
                            .py(px(space::S3))
                            .gap(px(space::S5))
                            .items_center()
                            .child(div().size(px(6.)).rounded_full().bg(rgb(CYAN)))
                            .child(
                                div()
                                    .text_size(px(font::MICRO))
                                    .text_color(rgb(CYAN))
                                    .child("运行中…"),
                            ),
                    )
                })
                .child(div().ml_auto())
                .child(
                    Button::new("run-picker")
                        .outline()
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
                            .outline()
                            .small()
                            .label(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_run = Some(id.clone());
                                this.show_runs = false;
                                cx.notify();
                                this.reload(cx);
                            }))
                    }))
                }),
        );

        if evidence_count >= 8 {
            panel = panel.child(
                h_flex().items_center().gap(px(space::S8)).child(
                    div().flex_1().child(
                        Input::new(&self.draft.filter)
                            .id("evidence-filter")
                            .h(px(30.)),
                    ),
                ),
            );
        }

        if current.is_empty() {
            panel = panel.child(empty_state(
                IconName::CircleCheck,
                "尚未运行验收",
                "点击「快速验收」或「完整验收」，在此查看步骤结果与 UI 证据。",
            ));
        }

        if !current.is_empty() {
            let (color, summary) = verify_summary(&current);
            let total = current.iter().map(|step| step.duration).sum::<u64>();
            let tier = current
                .last()
                .map(|step| step.tier.clone())
                .unwrap_or_default();
            let (bg_token, border_token) = if color == rgb(GREEN) {
                (GREEN_SOFT, GREEN_BORDER)
            } else if color == rgb(CYAN) {
                (CYAN_BG, HAIRLINE)
            } else {
                (RED_SOFT, RED_BORDER)
            };
            panel = panel.child(
                h_flex()
                    .items_center()
                    .gap(px(space::S10))
                    .rounded(px(radius::CARD))
                    .border(px(1.))
                    .border_color(rgb(border_token))
                    .bg(rgb(bg_token))
                    .shadow(elevation::specular())
                    .px(px(space::S14))
                    .py(px(space::S10))
                    .child(
                        div()
                            .text_size(px(font::LABEL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color)
                            .child(verify_text(summary)),
                    )
                    .child(
                        div()
                            .font_family("Cascadia Code")
                            .text_size(px(font::MICRO))
                            .text_color(rgb(SECONDARY))
                            .child(verify_text(format!("耗时 {}", format_duration(total)))),
                    )
                    .child(
                        div().ml_auto().child(
                            Button::new("verify-rerun")
                                .outline()
                                .small()
                                .icon(IconName::RefreshCw)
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
            let preview_body: AnyElement = match preview {
                Preview::Picture(image) => div()
                    .id("evidence-picture")
                    .test_support()
                    .w_full()
                    .h(px(270.))
                    .flex_none()
                    .p(px(space::S8))
                    .child(
                        img(image.clone())
                            .w_full()
                            .h_full()
                            .object_fit(ObjectFit::Contain),
                    )
                    .into_any_element(),
                Preview::Text(text) => div()
                    .id("evidence-text")
                    .test_support()
                    .max_h(px(280.))
                    .flex_none()
                    .overflow_y_scroll()
                    .p(px(space::S12))
                    .font_family("Cascadia Code")
                    .text_size(px(font::META))
                    .line_height(px(18.))
                    .text_color(rgb(INK))
                    .child(verify_text(text.clone()))
                    .into_any_element(),
                Preview::Markdown(text) => {
                    let height = (text.lines().count() as f32 * 22.0 + 24.0).clamp(200.0, 360.0);
                    div()
                        .id("evidence-markdown-scroll")
                        .w_full()
                        .max_w(px(796.))
                        .mx_auto()
                        .h(px(height))
                        .flex_none()
                        .overflow_y_scroll()
                        .p(px(space::S8))
                        .test_support()
                        .child(markdown_view(text))
                        .into_any_element()
                }
            };
            panel = panel.child(
                v_flex()
                    .rounded(px(radius::CARD))
                    .border(px(1.))
                    .border_color(rgb(HAIRLINE))
                    .bg(rgb(CANVAS))
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .px(px(space::S12))
                            .py(px(space::S8))
                            .border_b(px(1.))
                            .border_color(rgb(HAIRLINE))
                            .bg(rgb(TITLEBAR))
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(font::META))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(SECONDARY))
                                    .child("证据预览"),
                            )
                            .child(div().ml_auto())
                            .child(
                                Button::new("close-evidence")
                                    .outline()
                                    .small()
                                    .label("收起证据")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.draft.evidence = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(preview_body),
            );
        }

        let failed_step = current.iter().find(|step| {
            !step.hook && !step.optional && step.status != "passed" && step.exit.is_some()
        });
        if let Some(failed_step) = failed_step {
            if self.task().is_some_and(|task| task.state == "NEEDS_YOU") {
                let run = failed_step.run.clone();
                panel = panel.child(
                    h_flex().child(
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
                    ),
                );
            }
        }

        for step in current.iter() {
            let (status_color, status_symbol) = verify_status(&step.status);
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
                    .py(px(space::S12))
                    .border_b_1()
                    .border_color(rgb(HAIRLINE))
                    .gap(px(space::S8))
                    .child(
                        h_flex()
                            .items_start()
                            .gap(px(space::S10))
                            .child(
                                div()
                                    .pt(px(space::S2))
                                    .text_size(px(font::META))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(status_color)
                                    .child(status_symbol),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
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
                                            .text_size(px(font::MICRO))
                                            .text_color(rgb(MUTED))
                                            .child(verify_text(subtitle)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family("Cascadia Code")
                                    .text_size(px(font::MICRO))
                                    .text_color(rgb(MUTED))
                                    .child(verify_text(format_duration(step.duration))),
                            ),
                    )
                    .when_some(index_error, |card, error| {
                        card.child(
                            div()
                                .rounded(px(radius::CHIP))
                                .bg(rgb(RED_SOFT))
                                .border(px(1.))
                                .border_color(rgb(RED_BORDER))
                                .px(px(space::S8))
                                .py(px(space::S5))
                                .text_size(px(font::MICRO))
                                .text_color(rgb(RED_TEXT))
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
                                .flex_wrap()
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
                            card = card.child(
                                div()
                                    .text_size(px(font::MICRO))
                                    .text_color(rgb(MUTED))
                                    .child(verify_text(if entries.is_empty() {
                                        "暂无附加证据"
                                    } else {
                                        "没有匹配的证据"
                                    })),
                            );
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
                                .gap(px(space::S10))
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
                                let is_picked = self.evidence_pick.as_ref()
                                    == Some(&(step.run.clone(), step.step, index));
                                let thumb =
                                    self.thumbs.get(&format!("{key}:{}", entry.name)).cloned();
                                let thumb_radius = radius::concentric(radius::CARD, space::S6);
                                let picture = if let Some(image) = thumb {
                                    div()
                                        .h(px(96.))
                                        .w_full()
                                        .rounded(px(thumb_radius))
                                        .bg(rgb(SIDEBAR))
                                        .overflow_hidden()
                                        .child(
                                            img(image)
                                                .h_full()
                                                .w_full()
                                                .object_fit(ObjectFit::Contain),
                                        )
                                        .into_any_element()
                                } else {
                                    div()
                                        .h(px(96.))
                                        .w_full()
                                        .rounded(px(thumb_radius))
                                        .bg(rgb(SUBTLE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(font::MICRO))
                                        .text_color(rgb(MUTED))
                                        .child(verify_text("点击加载截图"))
                                        .into_any_element()
                                };
                                grid = grid.child(
                                    v_flex()
                                        .id(SharedString::from(format!(
                                            "evidence-tile-{}-{}-{}",
                                            step.run, step.step, index
                                        )))
                                        .w(px(176.))
                                        .flex_grow(1.)
                                        .gap(px(space::S6))
                                        .rounded(px(radius::CARD))
                                        .border(px(1.))
                                        .border_color(if is_picked {
                                            rgb(INK)
                                        } else {
                                            rgb(HAIRLINE)
                                        })
                                        .bg(rgb(CANVAS))
                                        .when(is_picked, |card| card.shadow(focus_halo()))
                                        .p(px(space::S6))
                                        .hover(|style| style.border_color(rgb(HAIRLINE_STRONG)))
                                        .active(|style| style.bg(rgb(SUBTLE)))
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
                                        .text_size(px(font::MICRO))
                                        .text_color(rgb(MUTED))
                                        .child("聚焦截图卡片后按上下键切换"),
                                ),
                            );
                        }
                        if !others.is_empty() {
                            let mut row = h_flex().gap(px(space::S6)).flex_wrap();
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
                                row = row.child(
                                    Button::new(format!(
                                        "evidence-{}-{}-{}",
                                        step.run, step.step, name
                                    ))
                                    .outline()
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
                            card = card.child(row);
                        }
                        card
                    })
                    .when(entries.is_none(), |card| {
                        card.children(step.files.iter().enumerate().map(|(index, path)| {
                            let round = step.run.clone();
                            let index_step = step.step;
                            let path = path.clone();
                            Button::new(format!("evidence-{}-{}-{}", step.run, step.step, index))
                                .outline()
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
                                .rounded(px(radius::CONTROL))
                                .border(px(1.))
                                .border_color(rgb(HAIRLINE))
                                .bg(rgb(TITLEBAR))
                                .p(px(space::S10))
                                .font_family("Cascadia Code")
                                .text_size(px(font::MICRO))
                                .line_height(px(17.))
                                .text_color(rgb(SECONDARY))
                                .child(step.log.clone()),
                        )
                    }),
            );
        }
        panel
    }
}
