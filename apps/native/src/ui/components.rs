use super::{Screen, VelaApp, VerifyStep};
use crate::theme::{
    accent_muted, chrome_fg, elevation, font, is_reduce_motion, is_window_active, motion, radius,
    rgb, selection_bg, space, specular_on_ink, ACTIVE_SURFACE, AMBER, APPROVAL_BG, APPROVAL_BORDER,
    BLUE, CANVAS, CYAN, GREEN, GREEN_BG, HAIRLINE, HAIRLINE_STRONG, INK, MUTED, RED, SECONDARY,
    SIDEBAR, SLEEPING, SUBTLE,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex, v_flex, Icon, Sizable as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::f32::consts::FRAC_PI_2;
use std::time::{SystemTime, UNIX_EPOCH};
use vela_core::{Approval, Repository, Task};

/// 品牌标识（DESIGN.md §1：暖炭灰与暖纸白构成的简洁几何 `V` 徽标，配微弱顶部内高光）。
pub(super) fn brand_mark(size_px: f32) -> impl IntoElement {
    let radius_px = (size_px * 0.27).round();
    let text_px = (size_px * 0.54).round();
    div()
        .size(px(size_px))
        .flex_shrink_0()
        .rounded(px(radius_px))
        .bg(rgb(INK))
        .shadow(vec![specular_on_ink()])
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(CANVAS))
        .text_size(px(text_px))
        .line_height(px(text_px))
        .font_weight(FontWeight::BOLD)
        .child("V")
}

/// 快捷键微徽章（用于命令入口、审批提示与命令面板；顶部 1px 光学内高光）。
pub(super) fn kbd_chip(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(radius::CHIP))
        .bg(rgb(CANVAS))
        .border(px(1.))
        .border_color(rgb(HAIRLINE))
        .shadow(elevation::specular())
        .px(px(space::S5))
        .py(px(space::S2))
        .font_family("Cascadia Code")
        .text_size(px(font::MICRO))
        .line_height(px(13.))
        .text_color(chrome_fg(SECONDARY))
        .child(label.into())
}

/// 窗口右上角原生控制按钮（最小化 / 最大化 / 关闭；失焦柔退 + pointer-down 即刻反馈）。
pub(super) fn window_button(
    icon: IconName,
    area: WindowControlArea,
    is_close: bool,
) -> impl IntoElement {
    let id = match area {
        WindowControlArea::Min => "win-min",
        WindowControlArea::Max => "win-max",
        WindowControlArea::Close => "win-close",
        _ => "win-control",
    };
    div()
        .id(id)
        .w(px(46.))
        .h_full()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .window_control_area(area)
        .text_color(chrome_fg(SECONDARY))
        .hover(move |style| {
            if is_close {
                style.bg(rgb(RED)).text_color(rgb(CANVAS))
            } else {
                style.bg(rgb(SUBTLE)).text_color(rgb(INK))
            }
        })
        .active(move |style| {
            if is_close {
                style.bg(rgb(RED)).text_color(rgb(CANVAS)).opacity(0.84)
            } else {
                style.bg(rgb(ACTIVE_SURFACE)).text_color(rgb(INK))
            }
        })
        .child(Icon::new(icon).with_size(px(14.)))
}

/// Apple 同心滑动分段控件（`Vela | Agents`：`SEGMENT_TROUGH` 10px 底槽 + `S3` 内边距 → 7px 同心滑块，
/// 切换时以 `snappy` 状态弹簧可打断滑移，窗口失焦时柔退阴影与饱和度）。
pub(super) fn segmented_control(
    agents_active: bool,
    pending_approvals: usize,
    cx: &mut Context<VelaApp>,
) -> impl IntoElement {
    let thumb_radius = radius::concentric(radius::SEGMENT_TROUGH, space::S3);
    let active_window = is_window_active();
    let thumb_target = if agents_active { 0.5_f32 } else { 0.0_f32 };

    let thumb = div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(relative(0.5))
        .rounded(px(thumb_radius))
        .bg(if active_window {
            rgb(CANVAS)
        } else {
            selection_bg()
        })
        .when(active_window, |el| el.shadow(elevation::segment()))
        .with_spring(
            "sidebar-segment-thumb",
            motion::snappy_spring(thumb_target),
            |el, frac| el.left(relative(frac)),
        );

    let item = |label: &'static str,
                badge: usize,
                active: bool,
                screen: Screen,
                cx: &mut Context<VelaApp>| {
        h_flex()
            .id(format!("segment-{label}"))
            .test_support()
            .flex_1()
            .h_full()
            .rounded(px(thumb_radius))
            .items_center()
            .justify_center()
            .gap(px(space::S5))
            .text_size(px(font::META))
            .line_height(px(16.))
            .cursor_pointer()
            .when(active, |this| {
                this.text_color(chrome_fg(INK))
                    .font_weight(FontWeight::SEMIBOLD)
                    .active(|style| style.opacity(0.78))
            })
            .when(!active, |this| {
                this.text_color(chrome_fg(SECONDARY))
                    .hover(|style| style.text_color(rgb(INK)))
                    .active(|style| style.text_color(rgb(INK)).opacity(0.72))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.screen = screen;
                this.sidebar_collapsed = false;
                this.reload(cx);
                cx.notify();
            }))
            .child(label)
            .when(badge > 0, |this| {
                this.child(
                    div()
                        .min_w(px(16.))
                        .h(px(16.))
                        .px(px(space::S4))
                        .rounded(px(radius::PILL))
                        .bg(accent_muted(AMBER))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.))
                        .line_height(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(CANVAS))
                        .child(badge.to_string()),
                )
            })
    };

    div()
        .id("sidebar-segmented")
        .w_full()
        .h(px(34.))
        .p(px(space::S3))
        .rounded(px(radius::SEGMENT_TROUGH))
        .bg(rgb(SUBTLE))
        .child(
            div().relative().size_full().child(thumb).child(
                h_flex()
                    .relative()
                    .size_full()
                    .items_center()
                    .child(item("Vela", 0, !agents_active, Screen::Vela, cx))
                    .child(item(
                        "Agents",
                        pending_approvals,
                        agents_active,
                        Screen::Agents,
                        cx,
                    )),
            ),
        )
}

/// 无边框内联工具折叠行（DESIGN.md §5.2 & AGENTS.md 红线：严格无背景、无边框、无阴影，
/// 单行 12px MUTED 文本；点击时箭头以 `snappy` 弹簧顺滑旋转 90°，详情以 `smooth` 弹簧配左细线展开）。
pub(super) fn tool_disclosure_row(
    call_id: &str,
    label: &str,
    status: &str,
    expanded: bool,
    compact: bool,
    cx: &mut Context<VelaApp>,
) -> impl IntoElement {
    let key = if call_id.is_empty() {
        format!("{label}:{status}")
    } else {
        call_id.to_owned()
    };
    let toggle_key = key.clone();
    let chevron_id = ElementId::Name(format!("tool-chevron-{key}").into());
    let detail_id = ElementId::Name(format!("tool-detail-{key}").into());
    let row_id = ElementId::Name(format!("tool-row-{key}").into());
    let chevron_angle = if expanded { FRAC_PI_2 } else { 0.0 };

    let chevron = Icon::new(IconName::ChevronRight)
        .with_size(px(if compact { 10. } else { 11. }))
        .text_color(rgb(MUTED))
        .with_spring(
            chevron_id,
            motion::snappy_spring(chevron_angle),
            |icon, angle| icon.rotate(radians(angle)),
        );

    let header = h_flex()
        .id(row_id)
        .test_support()
        .py(px(if compact { space::S2 } else { space::S3 }))
        .gap(px(if compact { space::S5 } else { space::S6 }))
        .items_center()
        .cursor_pointer()
        .text_size(px(font::META))
        .line_height(px(17.))
        .text_color(rgb(MUTED))
        .hover(|style| style.text_color(rgb(SECONDARY)))
        .active(|style| style.text_color(rgb(INK)))
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_tool(toggle_key.clone(), cx)))
        .child(chevron)
        .child(div().min_w_0().truncate().child(label.to_owned()))
        .child(
            div()
                .flex_shrink_0()
                .text_color(rgb(MUTED))
                .child(format!("· {status}")),
        );

    let detail = expanded.then(|| {
        let mut detail_box = v_flex()
            .id(ElementId::Name(format!("tool-detail-panel-{key}").into()))
            .test_support()
            .ml(px(space::S5))
            .pl(px(space::S10))
            .py(px(space::S4))
            .border_l(px(1.))
            .border_color(rgb(HAIRLINE))
            .gap(px(space::S2))
            .text_size(px(font::MICRO))
            .line_height(px(16.))
            .text_color(rgb(MUTED))
            .child(format!("状态：{status}"));
        if !call_id.is_empty() {
            detail_box = detail_box.child(
                div()
                    .font_family("Cascadia Code")
                    .text_color(rgb(MUTED))
                    .child(format!("调用：{call_id}")),
            );
        }
        detail_box.with_animation(detail_id, motion::smooth_anim(), |el, t| {
            let opacity = (0.25 + 0.75 * t).clamp(0.0, 1.0);
            if is_reduce_motion() {
                el.opacity(opacity)
            } else {
                el.opacity(opacity).mt(px(-4. * (1. - t)))
            }
        })
    });

    v_flex()
        .when(!compact, |this| this.pl(px(space::S32 + space::S4)))
        .child(header)
        .when_some(detail, |this, panel| this.child(panel))
}

/// Focus 右侧面板标签页按钮（底部 2px 圆润弹簧指示条 + 可选语义状态点 + 即刻按下反馈）。
pub(super) fn tab_button(
    label: &'static str,
    indicator: Option<Rgba>,
    active: bool,
    index: usize,
    cx: &mut Context<VelaApp>,
) -> impl IntoElement {
    let active_bar = div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(px(2.))
        .rounded_full()
        .bg(chrome_fg(INK))
        .with_spring(
            ElementId::Name(format!("tab-bar-{label}").into()),
            motion::snappy_spring(if active { 1.0_f32 } else { 0.0_f32 }),
            |el, v| {
                let p = v.clamp(0.0, 1.0);
                el.opacity(p).mx(px(space::S6 * (1.0 - p)))
            },
        );

    h_flex()
        .id(format!("tab-{label}"))
        .test_support()
        .relative()
        .h_full()
        .px(px(space::S6))
        .gap(px(space::S5))
        .items_center()
        .text_size(px(font::LABEL))
        .line_height(px(18.))
        .cursor_pointer()
        .text_color(if active {
            chrome_fg(INK)
        } else {
            chrome_fg(SECONDARY)
        })
        .when(active, |this| {
            this.font_weight(FontWeight::SEMIBOLD)
                .active(|style| style.opacity(0.76))
        })
        .when(!active, |this| {
            this.hover(|style| style.text_color(rgb(INK)))
                .active(|style| style.text_color(rgb(INK)).opacity(0.72))
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.right_tab = index;
            this.diff_seq = -1;
            this.reload(cx);
            cx.notify();
        }))
        .child(label)
        .when_some(indicator, |this, color| {
            this.child(div().size(px(6.)).flex_shrink_0().rounded_full().bg(color))
        })
        .child(active_bar)
}

pub(super) fn session_button(approval: &Approval, cx: &mut Context<VelaApp>) -> impl IntoElement {
    let request = approval.request.clone();
    Button::new(format!("allow-session-{request}"))
        .outline()
        .small()
        .label("本会话允许")
        .on_click(cx.listener(move |this, _, _, cx| this.decide(&request, "allow_session", cx)))
}

pub(super) fn approval_keys(approval: &Approval, cx: &mut Context<VelaApp>) -> impl IntoElement {
    let request = approval.request.clone();
    div()
        .id(format!("approval-keys-{request}"))
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .px(px(space::S6))
        .py(px(space::S2))
        .rounded(px(radius::CHIP))
        .text_size(px(font::MICRO))
        .line_height(px(15.))
        .text_color(rgb(SECONDARY))
        .hover(|style| style.bg(rgb(APPROVAL_BORDER)).text_color(rgb(INK)))
        .active(|style| {
            style
                .bg(rgb(APPROVAL_BORDER))
                .text_color(rgb(INK))
                .opacity(0.84)
        })
        .focus(|style| {
            style
                .bg(rgb(APPROVAL_BORDER))
                .text_color(rgb(INK))
                .shadow(crate::theme::focus_halo())
        })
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

/// 统一暖奶油审批卡片（DESIGN.md §5：对话流、Focus 左栏、Agents 总览复用同一套层次；顶部 1px 光学内高光）。
pub(super) fn approval_card(
    approval: &Approval,
    headline: Option<String>,
    id_prefix: &'static str,
    cx: &mut Context<VelaApp>,
) -> impl IntoElement {
    let inner_cmd_radius = radius::concentric(radius::CARD, space::S4);
    v_flex()
        .rounded(px(radius::CARD))
        .border(px(1.))
        .border_color(rgb(APPROVAL_BORDER))
        .bg(rgb(APPROVAL_BG))
        .shadow(elevation::specular())
        .p(px(space::S16))
        .gap(px(space::S10))
        .child(
            h_flex()
                .gap(px(space::S8))
                .items_center()
                .flex_wrap()
                .child(
                    h_flex()
                        .gap(px(space::S6))
                        .items_center()
                        .child(
                            div()
                                .size(px(7.))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(accent_muted(AMBER)),
                        )
                        .child(
                            div()
                                .text_size(px(font::META))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(accent_muted(AMBER))
                                .child(if headline.is_some() {
                                    "NEEDS YOU"
                                } else {
                                    "需要你的批准"
                                }),
                        ),
                )
                .child(div().ml_auto().child(approval_keys(approval, cx))),
        )
        .when_some(headline, |card, title| {
            card.child(
                div()
                    .text_size(px(font::TITLE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK))
                    .child(title),
            )
        })
        .child(
            div()
                .text_size(px(font::META))
                .text_color(rgb(SECONDARY))
                .child(format!("{} · {}", approval.rule, approval.reason)),
        )
        .child(
            div()
                .rounded(px(inner_cmd_radius))
                .bg(rgb(CANVAS))
                .border(px(1.))
                .border_color(rgb(APPROVAL_BORDER))
                .shadow(elevation::specular())
                .px(px(space::S12))
                .py(px(space::S8))
                .font_family("Cascadia Code")
                .text_size(px(font::META))
                .text_color(rgb(INK))
                .child(format!("$ {}", approval.target)),
        )
        .child(
            h_flex()
                .justify_end()
                .items_center()
                .gap(px(space::S8))
                .child(
                    Button::new(format!("{id_prefix}deny-{}", approval.request))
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
                    Button::new(format!("{id_prefix}allow-{}", approval.request))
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

pub(super) fn sleep_button(task: &Task, cx: &mut Context<VelaApp>) -> impl IntoElement {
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

/// Agents 总览看板列（浅暖灰底托 + 独立纸白任务卡 + 克制空态）。
pub(super) fn task_column(
    title: &'static str,
    accent: u32,
    empty_hint: &'static str,
    tasks: Vec<Task>,
    repos: &[Repository],
    cx: &mut Context<VelaApp>,
) -> impl IntoElement {
    let count = tasks.len();
    let inner_card_radius = radius::concentric(radius::CARD, space::S4);
    let mut col = v_flex()
        .flex_1()
        .min_w_0()
        .rounded(px(radius::CARD))
        .border(px(1.))
        .border_color(rgb(HAIRLINE))
        .bg(rgb(SIDEBAR))
        .p(px(space::S12))
        .gap(px(space::S10))
        .child(
            h_flex()
                .px(px(space::S4))
                .items_center()
                .gap(px(space::S6))
                .child(
                    div()
                        .size(px(7.))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(accent_muted(accent)),
                )
                .child(
                    div()
                        .text_size(px(font::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(SECONDARY))
                        .child(title),
                )
                .child(
                    div()
                        .rounded(px(radius::PILL))
                        .bg(rgb(ACTIVE_SURFACE))
                        .px(px(space::S6))
                        .py(px(space::S2))
                        .text_size(px(font::MICRO))
                        .text_color(rgb(SECONDARY))
                        .child(count.to_string()),
                ),
        );
    if tasks.is_empty() {
        return col.child(
            div()
                .rounded(px(inner_card_radius))
                .border(px(1.))
                .border_color(rgb(HAIRLINE))
                .bg(rgb(CANVAS))
                .py(px(space::S24))
                .px(px(space::S16))
                .text_center()
                .text_size(px(font::META))
                .text_color(rgb(MUTED))
                .child(empty_hint),
        );
    }
    for task in tasks {
        let id = task.id.clone();
        let card_id = task.id.clone();
        let repo_name = repos
            .iter()
            .find(|repo| repo.id == task.repo)
            .map(|repo| repo.name.clone())
            .unwrap_or_default();
        let port = task.ports.values().next().copied().filter(|p| *p > 0);
        col = col.child(
            v_flex()
                .id(format!("agent-card-{card_id}"))
                .rounded(px(inner_card_radius))
                .border(px(1.))
                .border_color(rgb(HAIRLINE))
                .bg(rgb(CANVAS))
                .shadow(elevation::specular())
                .p(px(space::S14))
                .gap(px(space::S8))
                .hover(|style| style.border_color(rgb(HAIRLINE_STRONG)))
                .active(|style| style.bg(rgb(SUBTLE)).border_color(rgb(HAIRLINE_STRONG)))
                .child(
                    h_flex()
                        .gap(px(space::S8))
                        .items_center()
                        .child(status_dot(
                            &task.state,
                            ElementId::Name(format!("task-branch-dot:{}", task.id).into()),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(font::LABEL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(INK))
                                .child(task.branch.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(font::MICRO))
                                .text_color(rgb(MUTED))
                                .child(relative_time(task.updated)),
                        ),
                )
                .child(
                    div()
                        .text_size(px(font::META))
                        .text_color(rgb(SECONDARY))
                        .line_height(px(18.))
                        .child(task.title.clone()),
                )
                .child(
                    h_flex()
                        .pt(px(space::S2))
                        .gap(px(space::S6))
                        .items_center()
                        .flex_wrap()
                        .when(!repo_name.is_empty(), |row| row.child(meta_pill(repo_name)))
                        .child(meta_pill(task.engine.clone()))
                        .when_some(port, |row, port| {
                            row.child(
                                div()
                                    .rounded(px(radius::CHIP))
                                    .bg(rgb(GREEN_BG))
                                    .px(px(space::S6))
                                    .py(px(space::S2))
                                    .font_family("Cascadia Code")
                                    .text_size(px(font::MICRO))
                                    .text_color(rgb(GREEN))
                                    .child(format!(":{port}")),
                            )
                        })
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

/// 轻灰元信息标签（仓库名、引擎名、分支标签）。
pub(super) fn meta_pill(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .rounded(px(radius::CHIP))
        .bg(rgb(SUBTLE))
        .px(px(space::S7))
        .py(px(space::S2))
        .text_size(px(font::MICRO))
        .text_color(rgb(SECONDARY))
        .child(label.into())
}

/// 克制的空状态占位视图。
pub(super) fn empty_state(
    icon: IconName,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
) -> impl IntoElement {
    v_flex()
        .flex_1()
        .items_center()
        .justify_center()
        .py(px(space::S48))
        .px(px(space::S24))
        .gap(px(space::S8))
        .child(
            div()
                .size(px(36.))
                .rounded(px(radius::concentric(radius::CARD, space::S2)))
                .bg(rgb(SUBTLE))
                .shadow(elevation::specular())
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(icon).with_size(px(16.)).text_color(rgb(MUTED))),
        )
        .child(
            div()
                .text_size(px(font::LABEL))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(SECONDARY))
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(font::META))
                .text_color(rgb(MUTED))
                .child(subtitle.into()),
        )
}

pub(super) fn verify_word(status: &str) -> &'static str {
    match status {
        "passed" => "已通过",
        "running" => "运行中",
        "cancelled" => "已停止",
        "skipped" => "已跳过",
        "timeout" => "超时",
        _ => "失败",
    }
}

pub(super) fn format_duration(ms: u64) -> String {
    if ms >= 1000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{ms}ms")
    }
}

pub(super) fn verify_text(label: impl Into<SharedString>) -> impl IntoElement {
    let text = label.into();
    text.clone().test_text(text)
}

pub(super) fn evidence_chip(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .rounded(px(radius::CHIP))
        .bg(rgb(SUBTLE))
        .px(px(space::S7))
        .py(px(space::S3))
        .text_size(px(font::MICRO))
        .text_color(rgb(SECONDARY))
        .child(verify_text(label))
}

pub(super) fn verify_subtitle(step: &VerifyStep) -> String {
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
pub(super) fn verify_summary(steps: &[VerifyStep]) -> (Rgba, String) {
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

pub(super) fn verify_status(status: &str) -> (Rgba, &'static str) {
    match status {
        "passed" => (rgb(GREEN), "✓"),
        "running" => (rgb(CYAN), "运行中"),
        "cancelled" => (rgb(SECONDARY), "已停止"),
        "skipped" => (rgb(SECONDARY), "已跳过"),
        "timeout" => (rgb(RED), "超时"),
        _ => (rgb(RED), "×"),
    }
}

pub(super) fn status_color(state: &str) -> Rgba {
    accent_muted(match state {
        "WORKING" => BLUE,
        "NEEDS_YOU" => AMBER,
        "VERIFYING" => CYAN,
        "READY_FOR_REVIEW" => GREEN,
        "FAILED" | "CONFLICT" => RED,
        _ => SLEEPING,
    })
}

/// 任务状态点。仅 `WORKING` 按 DESIGN.md §5 允许缓慢低幅呼吸（减弱动态时静止），其余静态。
pub(super) fn status_dot(state: &str, id: ElementId) -> AnyElement {
    let dot = || {
        div()
            .size(px(7.))
            .flex_shrink_0()
            .rounded_full()
            .bg(status_color(state))
    };
    if state == "WORKING" && !is_reduce_motion() {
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

pub(super) fn relative_time(ms: i64) -> String {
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
