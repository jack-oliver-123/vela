use super::components::{
    brand_mark, kbd_chip, relative_time, segmented_control, status_dot, window_button,
};
use super::{Screen, VelaApp};
use crate::desktop::Action as DesktopAction;
use crate::theme::{
    accent_muted, chrome_fg, elevation, font, is_reduce_motion, is_window_active, motion, radius,
    rgb, scroll_edge_shadow_top, selection_bg, space, surface_tint, ACTIVE_SURFACE, AMBER, DARK,
    GREEN, HAIRLINE, HAIRLINE_STRONG, INK, MUTED, RED, SECONDARY, SIDEBAR, SUBTLE, TITLEBAR,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex, v_flex, Icon, Sizable as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

impl VelaApp {
    /// 统一 44px 无边框顶栏（Apple Wayfinding：导航面包屑 + 可收起侧栏入口 + 上下文动作 + 失焦退让 + 柔化滚动底缘）。
    pub(super) fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let task = self.task();
        let active_window = is_window_active();
        let sidebar_visible = self.sidebar_visible();
        let sidebar_icon = if sidebar_visible {
            IconName::PanelLeftClose
        } else {
            IconName::PanelLeftOpen
        };

        let breadcrumb: AnyElement = match self.screen {
            Screen::Focus => {
                let branch = task
                    .as_ref()
                    .map(|task| task.branch.clone())
                    .unwrap_or_else(|| "工作区".into());
                let repo_name = task
                    .as_ref()
                    .and_then(|task| self.repo(&task.repo))
                    .map(|repo| repo.name);
                h_flex()
                    .items_center()
                    .gap(px(space::S6))
                    .min_w_0()
                    .child(
                        h_flex()
                            .id("back-agents")
                            .test_support()
                            .h(px(28.))
                            .px(px(space::S8))
                            .rounded(px(radius::CONTROL))
                            .items_center()
                            .gap(px(space::S4))
                            .cursor_pointer()
                            .text_size(px(font::META))
                            .line_height(px(16.))
                            .text_color(chrome_fg(SECONDARY))
                            .hover(|style| style.bg(rgb(SUBTLE)).text_color(rgb(INK)))
                            .active(|style| {
                                style
                                    .bg(rgb(ACTIVE_SURFACE))
                                    .text_color(rgb(INK))
                                    .opacity(0.86)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.screen = Screen::Agents;
                                this.sidebar_collapsed = false;
                                this.reload(cx);
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::ArrowLeft).with_size(px(13.)))
                            .child("Agents"),
                    )
                    .child(
                        div()
                            .text_size(px(font::META))
                            .text_color(chrome_fg(MUTED))
                            .child("/"),
                    )
                    .when_some(repo_name, |row, name| {
                        row.child(
                            div()
                                .text_size(px(font::META))
                                .text_color(chrome_fg(SECONDARY))
                                .child(name),
                        )
                        .child(
                            div()
                                .text_size(px(font::META))
                                .text_color(chrome_fg(MUTED))
                                .child("/"),
                        )
                    })
                    .child(
                        div()
                            .truncate()
                            .text_size(px(font::LABEL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome_fg(INK))
                            .child(branch),
                    )
                    .into_any_element()
            }
            Screen::Agents => h_flex()
                .items_center()
                .gap(px(space::S6))
                .child(
                    div()
                        .text_size(px(font::LABEL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(chrome_fg(INK))
                        .child("Agents"),
                )
                .child(
                    div()
                        .text_size(px(font::META))
                        .text_color(chrome_fg(MUTED))
                        .child("·"),
                )
                .child(
                    div()
                        .text_size(px(font::META))
                        .text_color(chrome_fg(SECONDARY))
                        .child("总览"),
                )
                .into_any_element(),
            Screen::Vela => {
                if let Some(task) = task.as_ref() {
                    let repo_name = self
                        .repo(&task.repo)
                        .map(|repo| repo.name)
                        .unwrap_or_default();
                    h_flex()
                        .items_center()
                        .gap(px(space::S6))
                        .min_w_0()
                        .when(!repo_name.is_empty(), |row| {
                            row.child(
                                div()
                                    .text_size(px(font::META))
                                    .text_color(chrome_fg(SECONDARY))
                                    .child(repo_name),
                            )
                            .child(
                                div()
                                    .text_size(px(font::META))
                                    .text_color(chrome_fg(MUTED))
                                    .child("/"),
                            )
                        })
                        .child(status_dot(
                            &task.state,
                            ElementId::Name(format!("header-dot:{}", task.id).into()),
                        ))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(font::LABEL))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(chrome_fg(INK))
                                .child(task.title.clone()),
                        )
                        .into_any_element()
                } else {
                    div()
                        .text_size(px(font::LABEL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(chrome_fg(INK))
                        .child("Vela")
                        .into_any_element()
                }
            }
        };

        h_flex()
            .id("titlebar")
            .relative()
            .h(px(44.))
            .w_full()
            .flex_shrink_0()
            .items_center()
            .gap(px(space::S8))
            .pl(px(space::S10))
            .border_b(px(1.))
            .border_color(surface_tint(
                HAIRLINE,
                if active_window { 0.85 } else { 0.55 },
            ))
            .bg(rgb(TITLEBAR))
            .when(active_window, |bar| bar.shadow(scroll_edge_shadow_top()))
            .child(
                div()
                    .id("toggle-sidebar-btn")
                    .test_support()
                    .size(px(28.))
                    .flex_shrink_0()
                    .rounded(px(radius::CONTROL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(chrome_fg(SECONDARY))
                    .hover(|style| style.bg(rgb(SUBTLE)).text_color(rgb(INK)))
                    .active(|style| {
                        style
                            .bg(rgb(ACTIVE_SURFACE))
                            .text_color(rgb(INK))
                            .opacity(0.86)
                    })
                    .on_click(
                        cx.listener(|this, _, _, cx| this.command(DesktopAction::Sidebar, cx)),
                    )
                    .child(Icon::new(sidebar_icon).with_size(px(15.))),
            )
            .child(
                div()
                    .id("header-brand")
                    .size(px(28.))
                    .flex_shrink_0()
                    .rounded(px(radius::CONTROL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(!active_window, |el| el.opacity(0.72))
                    .hover(|style| style.bg(rgb(SUBTLE)))
                    .active(|style| style.bg(rgb(ACTIVE_SURFACE)).opacity(0.84))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.screen = Screen::Vela;
                        this.selected_task = None;
                        this.sidebar_collapsed = false;
                        cx.notify();
                    }))
                    .child(brand_mark(22.)),
            )
            .child(div().min_w_0().flex_shrink(1.).child(breadcrumb))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .min_w(px(24.))
                    .window_control_area(WindowControlArea::Drag),
            )
            .when(self.screen == Screen::Vela && task.is_some(), |bar| {
                bar.child(
                    h_flex()
                        .id("enter-focus")
                        .h(px(28.))
                        .px(px(space::S9))
                        .rounded(px(radius::CONTROL))
                        .border(px(1.))
                        .border_color(rgb(HAIRLINE))
                        .bg(rgb(TITLEBAR))
                        .shadow(elevation::specular())
                        .items_center()
                        .gap(px(space::S5))
                        .cursor_pointer()
                        .text_size(px(font::META))
                        .line_height(px(16.))
                        .text_color(chrome_fg(SECONDARY))
                        .hover(|style| {
                            style
                                .bg(rgb(SUBTLE))
                                .border_color(rgb(HAIRLINE_STRONG))
                                .text_color(rgb(INK))
                        })
                        .active(|style| {
                            style
                                .bg(rgb(ACTIVE_SURFACE))
                                .border_color(rgb(HAIRLINE_STRONG))
                                .text_color(rgb(INK))
                                .opacity(0.88)
                        })
                        .on_click(
                            cx.listener(|this, _, _, cx| this.command(DesktopAction::Review, cx)),
                        )
                        .child(Icon::new(IconName::PanelRight).with_size(px(13.)))
                        .child("审查"),
                )
            })
            .child(
                h_flex()
                    .id("commands")
                    .test_support()
                    .cursor_pointer()
                    .h(px(28.))
                    .w(px(188.))
                    .rounded(px(radius::CONTROL))
                    .border(px(1.))
                    .border_color(rgb(HAIRLINE))
                    .bg(rgb(SUBTLE))
                    .px(px(space::S8))
                    .items_center()
                    .gap(px(space::S6))
                    .hover(|style| {
                        style
                            .bg(rgb(ACTIVE_SURFACE))
                            .border_color(rgb(HAIRLINE_STRONG))
                    })
                    .active(|style| {
                        style
                            .bg(rgb(ACTIVE_SURFACE))
                            .border_color(rgb(HAIRLINE_STRONG))
                            .opacity(0.84)
                    })
                    .on_click(
                        cx.listener(|this, _, _, cx| this.command(DesktopAction::Palette, cx)),
                    )
                    .child(
                        Icon::new(IconName::Search)
                            .with_size(px(13.))
                            .text_color(chrome_fg(MUTED)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(font::META))
                            .line_height(px(16.))
                            .text_color(chrome_fg(SECONDARY))
                            .child("命令"),
                    )
                    .child(kbd_chip("Ctrl+K")),
            )
            .child(
                Button::new("new")
                    .primary()
                    .small()
                    .icon(IconName::Plus)
                    .label("新建任务")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_new_task = true;
                        cx.notify();
                    })),
            )
            .child(
                h_flex()
                    .h_full()
                    .ml(px(space::S4))
                    .child(window_button(
                        IconName::WindowMinimize,
                        WindowControlArea::Min,
                        false,
                    ))
                    .child(window_button(
                        IconName::WindowMaximize,
                        WindowControlArea::Max,
                        false,
                    ))
                    .child(window_button(
                        IconName::WindowClose,
                        WindowControlArea::Close,
                        true,
                    )),
            )
    }

    /// 极简单侧边栏（DESIGN.md §4：唯一可收起侧栏 220px，内缩胶囊选中 + Apple 滑动分段控件 + smooth 弹簧展开）。
    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_window = is_window_active();
        let (status_color, status) = if self.core.disconnected() {
            (RED, "已断开")
        } else if self.projection.retry.is_some() {
            (AMBER, "同步重试中")
        } else {
            (GREEN, "已连接")
        };
        let agents_active = self.screen == Screen::Agents;
        let pending_approvals = self.projection.approvals.len();

        let mut list = v_flex()
            .id("sidebar-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb(px(space::S12))
            .gap(px(space::S2));

        if self.repos.is_empty() {
            list = list.child(
                v_flex()
                    .mt(px(space::S12))
                    .mx(px(space::S12))
                    .p(px(space::S12))
                    .rounded(px(radius::concentric(radius::CARD, space::S2)))
                    .border(px(1.))
                    .border_color(rgb(HAIRLINE))
                    .gap(px(space::S8))
                    .child(
                        div()
                            .text_size(px(font::META))
                            .text_color(rgb(SECONDARY))
                            .child("尚未接入仓库"),
                    )
                    .child(
                        Button::new("sidebar-add-first-repo")
                            .outline()
                            .small()
                            .icon(IconName::Plus)
                            .label("添加 Git 仓库")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_repo = true;
                                cx.notify();
                            })),
                    ),
            );
        } else {
            for (repo_idx, repo) in self.repos.iter().enumerate() {
                let tasks = self
                    .tasks
                    .iter()
                    .filter(|task| task.repo == repo.id)
                    .collect::<Vec<_>>();
                list = list.child(
                    h_flex()
                        .when(repo_idx > 0, |row| row.mt(px(space::S10)))
                        .mx(px(space::S8))
                        .h(px(28.))
                        .items_center()
                        .gap(px(space::S6))
                        .px(px(space::S8))
                        .child(
                            Icon::new(IconName::Folder)
                                .with_size(px(13.))
                                .text_color(chrome_fg(MUTED)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(font::META))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(chrome_fg(SECONDARY))
                                .child(repo.name.clone()),
                        )
                        .when(!tasks.is_empty(), |row| {
                            row.child(
                                div()
                                    .text_size(px(font::MICRO))
                                    .text_color(chrome_fg(MUTED))
                                    .child(tasks.len().to_string()),
                            )
                        }),
                );
                for task in tasks {
                    let id = task.id.clone();
                    let active = self.selected_task.as_ref() == Some(&id);
                    list = list.child(
                        h_flex()
                            .id(format!("task-{id}"))
                            .mx(px(space::S8))
                            .h(px(32.))
                            .rounded(px(radius::CONTROL))
                            .px(px(space::S10))
                            .items_center()
                            .gap(px(space::S8))
                            .when(active, |this| {
                                this.bg(selection_bg())
                                    .font_weight(FontWeight::MEDIUM)
                                    .when(active_window, |el| el.shadow(elevation::specular()))
                                    .active(|style| style.bg(rgb(ACTIVE_SURFACE)).opacity(0.88))
                            })
                            .when(!active, |this| {
                                this.hover(|style| style.bg(rgb(SUBTLE)))
                                    .active(|style| style.bg(rgb(ACTIVE_SURFACE)).opacity(0.9))
                            })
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
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(font::LABEL))
                                    .line_height(px(18.))
                                    .text_color(if active { chrome_fg(INK) } else { rgb(INK) })
                                    .child(task.title.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(font::MICRO))
                                    .text_color(chrome_fg(MUTED))
                                    .child(relative_time(task.updated)),
                            ),
                    );
                }
            }
            list = list.child(
                h_flex()
                    .id("sidebar-add-repo")
                    .mt(px(space::S10))
                    .mx(px(space::S8))
                    .h(px(30.))
                    .rounded(px(radius::CONTROL))
                    .px(px(space::S8))
                    .items_center()
                    .gap(px(space::S6))
                    .cursor_pointer()
                    .text_size(px(font::META))
                    .text_color(chrome_fg(MUTED))
                    .hover(|style| style.bg(rgb(SUBTLE)).text_color(rgb(SECONDARY)))
                    .active(|style| {
                        style
                            .bg(rgb(ACTIVE_SURFACE))
                            .text_color(rgb(INK))
                            .opacity(0.88)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_repo = true;
                        cx.notify();
                    }))
                    .child(Icon::new(IconName::Plus).with_size(px(13.)))
                    .child("添加仓库"),
            );
        }

        let root = v_flex()
            .id("sidebar-root")
            .test_support()
            .w(px(220.))
            .h_full()
            .flex_shrink_0()
            .overflow_hidden()
            .border_r(px(1.))
            .border_color(rgb(HAIRLINE))
            .bg(rgb(SIDEBAR))
            .child(
                v_flex()
                    .px(px(space::S8))
                    .pt(px(space::S10))
                    .pb(px(space::S10))
                    .gap(px(space::S8))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(space::S4))
                            .child(
                                h_flex()
                                    .id("sidebar-environment")
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(30.))
                                    .px(px(space::S8))
                                    .rounded(px(radius::CONTROL))
                                    .items_center()
                                    .gap(px(space::S6))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(rgb(SUBTLE)))
                                    .active(|style| style.bg(rgb(ACTIVE_SURFACE)).opacity(0.88))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.command(DesktopAction::Palette, cx);
                                        this.list_distros(cx);
                                    }))
                                    .child(
                                        Icon::new(if self.environment.is_empty() {
                                            IconName::HardDrive
                                        } else {
                                            IconName::Globe
                                        })
                                        .with_size(px(13.))
                                        .text_color(chrome_fg(SECONDARY)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(font::LABEL))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(chrome_fg(INK))
                                            .child(self.environment_name()),
                                    )
                                    .child(
                                        Icon::new(IconName::ChevronsUpDown)
                                            .with_size(px(12.))
                                            .text_color(chrome_fg(MUTED)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("sidebar-home")
                                    .test_support()
                                    .size(px(30.))
                                    .flex_shrink_0()
                                    .rounded(px(radius::CONTROL))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(chrome_fg(SECONDARY))
                                    .hover(|style| style.bg(rgb(SUBTLE)).text_color(rgb(INK)))
                                    .active(|style| {
                                        style
                                            .bg(rgb(ACTIVE_SURFACE))
                                            .text_color(rgb(INK))
                                            .opacity(0.86)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.screen = Screen::Vela;
                                        this.selected_task = None;
                                        cx.notify();
                                    }))
                                    .child(Icon::new(IconName::Plus).with_size(px(14.))),
                            ),
                    )
                    .child(segmented_control(agents_active, pending_approvals, cx)),
            )
            .child(list)
            .child(
                h_flex()
                    .h(px(38.))
                    .px(px(space::S12))
                    .border_t(px(1.))
                    .border_color(rgb(HAIRLINE))
                    .items_center()
                    .gap(px(space::S6))
                    .child(
                        div()
                            .size(px(6.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(accent_muted(status_color)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(font::MICRO))
                            .text_color(chrome_fg(MUTED))
                            .child(format!("v{} · {status}", vela_core::VERSION)),
                    )
                    .child(
                        div()
                            .id("sidebar-theme")
                            .size(px(26.))
                            .rounded(px(radius::CHIP))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(chrome_fg(MUTED))
                            .hover(|style| style.bg(rgb(SUBTLE)).text_color(rgb(INK)))
                            .active(|style| {
                                style
                                    .bg(rgb(ACTIVE_SURFACE))
                                    .text_color(rgb(INK))
                                    .opacity(0.86)
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.theme(cx)))
                            .child(
                                Icon::new(if DARK.get() {
                                    IconName::Sun
                                } else {
                                    IconName::Moon
                                })
                                .with_size(px(13.)),
                            ),
                    )
                    .child(
                        div()
                            .id("sidebar-settings")
                            .size(px(26.))
                            .rounded(px(radius::CHIP))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(chrome_fg(MUTED))
                            .hover(|style| style.bg(rgb(SUBTLE)).text_color(rgb(INK)))
                            .active(|style| {
                                style
                                    .bg(rgb(ACTIVE_SURFACE))
                                    .text_color(rgb(INK))
                                    .opacity(0.86)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.command(DesktopAction::Palette, cx)
                            }))
                            .child(Icon::new(IconName::Settings2).with_size(px(13.))),
                    ),
            );

        if self.sidebar_anim_gen > 0 {
            let reduce = is_reduce_motion();
            root.with_animation(
                ("sidebar-reveal", self.sidebar_anim_gen),
                motion::smooth_anim(),
                move |el, t| {
                    let opacity = 0.35 + 0.65 * t;
                    if reduce {
                        el.opacity(opacity)
                    } else {
                        el.w(px(188. + 32. * t)).opacity(opacity)
                    }
                },
            )
            .into_any_element()
        } else {
            root.into_any_element()
        }
    }
}
