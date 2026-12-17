use super::components::kbd_chip;
use super::{Screen, VelaApp};
use crate::desktop::Action as DesktopAction;
use crate::theme::{
    elevation, focus_halo, font, is_reduce_motion, motion, radius, rgb, scrim, space,
    ACTIVE_SURFACE, CANVAS, DARK, GREEN, HAIRLINE, INK, MUTED, SECONDARY, SIDEBAR, SUBTLE,
    TITLEBAR,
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

const MODAL_ROW_RADIUS: f32 = radius::concentric(radius::MODAL, space::S8);

fn section_label(label: &'static str) -> impl IntoElement {
    div()
        .text_size(px(font::MICRO))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(MUTED))
        .child(label)
}

fn palette_row(
    id: &'static str,
    icon: IconName,
    label: impl Into<SharedString>,
    shortcut: Option<&'static str>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .focusable()
        .tab_stop(true)
        .h(px(34.))
        .px(px(space::S10))
        .rounded(px(MODAL_ROW_RADIUS))
        .items_center()
        .gap(px(space::S8))
        .cursor_pointer()
        .text_size(px(font::LABEL))
        .text_color(rgb(INK))
        .hover(|style| style.bg(rgb(SUBTLE)))
        .active(|style| style.bg(rgb(ACTIVE_SURFACE)))
        .focus(|style| style.bg(rgb(SUBTLE)).shadow(focus_halo()))
        .on_click(on_click)
        .child(
            Icon::new(icon)
                .with_size(px(14.))
                .text_color(rgb(SECONDARY)),
        )
        .child(div().flex_1().child(label.into()))
        .when_some(shortcut, |row, key| row.child(kbd_chip(key)))
}

impl VelaApp {
    pub(super) fn engine_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut choices = h_flex().gap(px(space::S6)).flex_wrap();
        for engine in &self.engines {
            let id = engine.id.clone();
            let selected = self.selected_engine == id;
            let probe_id = id.clone();
            choices = choices.child(
                h_flex()
                    .gap(px(space::S4))
                    .items_center()
                    .child(
                        h_flex()
                            .id(format!("engine-{id}"))
                            .focusable()
                            .tab_stop(true)
                            .h(px(30.))
                            .px(px(space::S10))
                            .rounded(px(radius::CONTROL))
                            .border(px(1.))
                            .border_color(if selected { rgb(INK) } else { rgb(HAIRLINE) })
                            .bg(if selected { rgb(SUBTLE) } else { rgb(CANVAS) })
                            .when(selected, |chip| {
                                chip.font_weight(FontWeight::MEDIUM)
                                    .shadow(elevation::segment())
                            })
                            .items_center()
                            .gap(px(space::S6))
                            .cursor_pointer()
                            .text_size(px(font::META))
                            .text_color(rgb(INK))
                            .hover(|style| style.bg(rgb(SUBTLE)))
                            .active(|style| style.bg(rgb(ACTIVE_SURFACE)))
                            .focus(|style| style.shadow(focus_halo()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_engine = id.clone();
                                cx.notify();
                            }))
                            .child(engine.name.clone())
                            .when(selected, |chip| {
                                chip.child(
                                    Icon::new(IconName::Check)
                                        .with_size(px(12.))
                                        .text_color(rgb(GREEN)),
                                )
                            }),
                    )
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

        v_flex()
            .gap(px(space::S8))
            .child(section_label("执行引擎"))
            .child(choices)
            .child(
                v_flex()
                    .rounded(px(radius::CARD))
                    .border(px(1.))
                    .border_color(rgb(HAIRLINE))
                    .bg(rgb(SIDEBAR))
                    .p(px(space::S8))
                    .gap(px(space::S6))
                    .child(
                        div()
                            .text_size(px(font::MICRO))
                            .text_color(rgb(MUTED))
                            .child("自定义 ACP 引擎"),
                    )
                    .child(
                        h_flex()
                            .gap(px(space::S6))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.engine_name).h(px(30.))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.engine_command).h(px(30.))),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(space::S6))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.engine_args).h(px(30.))),
                            )
                            .child(
                                Button::new("register-engine")
                                    .outline()
                                    .small()
                                    .label("注册")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_engine(window, cx)
                                    })),
                            ),
                    ),
            )
    }

    pub(super) fn mcp_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut row = h_flex().gap(px(space::S6)).flex_wrap();
        for template in &self.templates {
            let preset = template.preset.clone();
            let label = if template.command.is_some() {
                format!("添加 {}", template.name)
            } else {
                format!("{} 未就绪", template.name)
            };
            row = row.child(
                Button::new(format!("mcp-template-{preset}"))
                    .outline()
                    .small()
                    .label(label)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.add_mcp_template(&preset, cx)),
                    ),
            );
        }
        let mut servers = v_flex().gap(px(space::S4));
        for server in &self.mcps {
            let id = server.id.clone();
            let probe_id = id.clone();
            servers = servers.child(
                h_flex()
                    .gap(px(space::S8))
                    .items_center()
                    .px(px(space::S8))
                    .py(px(space::S5))
                    .rounded(px(radius::CONTROL))
                    .bg(rgb(SUBTLE))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(font::META))
                            .text_color(rgb(INK))
                            .child(format!("{} · {}", server.name, server.id)),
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
        v_flex()
            .gap(px(space::S6))
            .child(section_label("MCP · 按仓库启用"))
            .when(!self.templates.is_empty(), |box_el| box_el.child(row))
            .when(!self.mcps.is_empty(), |box_el| box_el.child(servers))
    }

    pub(super) fn palette(&self, cx: &mut Context<Self>) -> (&'static str, AnyElement) {
        if let Some(today) = &self.today {
            (
                "个人工作台",
                v_flex()
                    .px(px(space::S8))
                    .pb(px(space::S8))
                    .gap(px(space::S12))
                    .child(
                        div()
                            .id("today-lines")
                            .max_h(px(360.))
                            .overflow_y_scroll()
                            .rounded(px(MODAL_ROW_RADIUS))
                            .border(px(1.))
                            .border_color(rgb(HAIRLINE))
                            .bg(rgb(TITLEBAR))
                            .p(px(space::S12))
                            .text_size(px(font::META))
                            .line_height(px(20.))
                            .text_color(rgb(INK))
                            .child(today.clone()),
                    )
                    .child(
                        h_flex().justify_end().child(
                            Button::new("today-done")
                                .outline()
                                .small()
                                .label("返回命令")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.today = None;
                                    cx.notify();
                                })),
                        ),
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
                    .px(px(space::S8))
                    .pb(px(space::S8))
                    .gap(px(space::S10))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(space::S8))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(font::META))
                                    .text_color(rgb(SECONDARY))
                                    .child("随消息发送 · 关闭不撤回已发送"),
                            )
                            .child(
                                Button::new("memory-switch")
                                    .outline()
                                    .small()
                                    .label(if editor.enabled {
                                        "本会话已开启"
                                    } else {
                                        "本会话已关闭"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(editor) = this.memory.as_mut() {
                                            match this
                                                .core
                                                .set_memory(&editor.task, !editor.enabled)
                                            {
                                                Ok(()) => editor.enabled = !editor.enabled,
                                                Err(error) => this.error = error.to_string(),
                                            }
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                    .child(Textarea::new(&editor.input).h(px(220.)))
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(px(space::S8))
                            .child(
                                Button::new("memory-back")
                                    .outline()
                                    .small()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.memory = None;
                                        cx.notify();
                                    })),
                            )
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
                    .gap(px(space::S12))
                    .child(
                        v_flex()
                            .gap(px(space::S3))
                            .child(
                                div()
                                    .px(px(space::S10))
                                    .child(section_label("视图与工作台")),
                            )
                            .child(palette_row(
                                "today",
                                IconName::Calendar,
                                "Today 与账本",
                                Some("Ctrl+Shift+T"),
                                cx.listener(|this, _, _, cx| this.open_today(cx)),
                            ))
                            .child(palette_row(
                                "theme",
                                if DARK.get() {
                                    IconName::Sun
                                } else {
                                    IconName::Moon
                                },
                                if DARK.get() {
                                    "切换为浅色主题"
                                } else {
                                    "切换为深色主题"
                                },
                                Some("Ctrl+Shift+D"),
                                cx.listener(|this, _, _, cx| this.theme(cx)),
                            ))
                            .child(palette_row(
                                "toggle-sidebar",
                                IconName::PanelLeft,
                                "切换侧边栏",
                                Some("Ctrl+B"),
                                cx.listener(|this, _, _, cx| {
                                    this.command(DesktopAction::Sidebar, cx)
                                }),
                            ))
                            .child(palette_row(
                                "toggle-review",
                                IconName::PanelRight,
                                "切换审查区",
                                Some("Ctrl+\\"),
                                cx.listener(|this, _, _, cx| {
                                    this.command(DesktopAction::Review, cx)
                                }),
                            )),
                    )
                    .when(self.task().is_some(), |panel| {
                        panel.child(
                            v_flex()
                                .px(px(space::S8))
                                .gap(px(space::S6))
                                .pt(px(space::S8))
                                .border_t(px(1.))
                                .border_color(rgb(HAIRLINE))
                                .child(section_label("当前任务"))
                                .child(
                                    h_flex()
                                        .gap(px(space::S6))
                                        .flex_wrap()
                                        .children(
                                            [(false, "个人记忆"), (true, "项目记忆")]
                                                .into_iter()
                                                .map(|(project, label)| {
                                                    Button::new(label)
                                                        .outline()
                                                        .small()
                                                        .label(label)
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.edit_memory(
                                                                    project, window, cx,
                                                                )
                                                            },
                                                        ))
                                                }),
                                        )
                                        .children(
                                            [
                                                ("review", "AI 只读预审"),
                                                ("integrate", "临时集成检查"),
                                                ("deliver", "申请 Push + 草稿 PR/MR"),
                                            ]
                                            .into_iter()
                                            .map(
                                                |(action, label)| {
                                                    Button::new(action)
                                                        .outline()
                                                        .small()
                                                        .label(label)
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if let Some(task) = this.task() {
                                                                    this.show_commands = false;
                                                                    this.screen = Screen::Vela;
                                                                    if let Err(error) =
                                                                        this.core.review_action(
                                                                            &task.id, action,
                                                                        )
                                                                    {
                                                                        this.error =
                                                                            error.to_string();
                                                                    }
                                                                    cx.notify();
                                                                }
                                                            },
                                                        ))
                                                },
                                            ),
                                        ),
                                ),
                        )
                    })
                    .child(
                        v_flex()
                            .px(px(space::S8))
                            .gap(px(space::S6))
                            .pt(px(space::S8))
                            .border_t(px(1.))
                            .border_color(rgb(HAIRLINE))
                            .child(section_label("运行环境"))
                            .child(
                                h_flex()
                                    .gap(px(space::S6))
                                    .flex_wrap()
                                    .child(
                                        Button::new("local")
                                            .outline()
                                            .small()
                                            .label("Windows 本地")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.switch(String::new(), false, window, cx)
                                            })),
                                    )
                                    .child(
                                        Button::new("wsl-scan")
                                            .outline()
                                            .small()
                                            .label(if self.connecting {
                                                "正在连接…"
                                            } else {
                                                "检测 WSL"
                                            })
                                            .on_click(
                                                cx.listener(|this, _, _, cx| this.list_distros(cx)),
                                            ),
                                    )
                                    .children(self.distros.iter().cloned().enumerate().map(
                                        |(index, name)| {
                                            Button::new(("distro", index))
                                                .outline()
                                                .small()
                                                .label(format!("WSL · {name}"))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.switch(name.clone(), false, window, cx)
                                                    },
                                                ))
                                        },
                                    )),
                            ),
                    )
                    .child(
                        h_flex()
                            .px(px(space::S8))
                            .pt(px(space::S8))
                            .pb(px(space::S4))
                            .border_t(px(1.))
                            .border_color(rgb(HAIRLINE))
                            .items_center()
                            .gap(px(space::S8))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(font::MICRO))
                                    .text_color(rgb(MUTED))
                                    .child(self.desktop.as_ref().map_or_else(
                                        || "托盘不可用 · 关闭即退出".into(),
                                        |desktop| desktop.shortcuts(),
                                    )),
                            )
                            .child(
                                Button::new("dismiss-commands")
                                    .outline()
                                    .small()
                                    .label("关闭")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dismiss_overlays(cx);
                                    })),
                            ),
                    )
                    .into_any_element(),
            )
        }
    }

    /// 模态弹层与命令面板（半透明背景遮罩点击即关 + 柔和立体阴影 + 清晰标题栏与关闭按钮）。
    pub(super) fn overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.show_commands && !self.show_new_task && !self.show_repo {
            return None;
        }
        let width = if self.show_commands { 500. } else { 460. };
        let (title, body) =
            if self.show_commands {
                self.palette(cx)
            } else if self.show_new_task {
                (
                    "新建任务",
                    v_flex()
                        .px(px(space::S8))
                        .pb(px(space::S8))
                        .gap(px(space::S14))
                        .child(
                            v_flex()
                                .gap(px(space::S6))
                                .child(section_label("任务标题"))
                                .child(Input::new(&self.title).h(px(34.))),
                        )
                        .child(self.engine_picker(cx))
                        .child(self.mcp_picker(cx))
                        .child(
                            div()
                                .text_size(px(font::MICRO))
                                .text_color(rgb(MUTED))
                                .child("隔离 Worktree · 配置变更后需重新信任"),
                        )
                        .child(
                            h_flex()
                                .pt(px(space::S8))
                                .border_t(px(1.))
                                .border_color(rgb(HAIRLINE))
                                .justify_end()
                                .gap(px(space::S8))
                                .child(
                                    Button::new("cancel-task")
                                        .outline()
                                        .small()
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.dismiss_overlays(cx);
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
                        .px(px(space::S8))
                        .pb(px(space::S8))
                        .gap(px(space::S14))
                        .child(
                            v_flex()
                                .gap(px(space::S6))
                                .child(section_label("本地仓库路径"))
                                .child(Input::new(&self.path).h(px(34.))),
                        )
                        .child(
                            h_flex()
                                .pt(px(space::S8))
                                .border_t(px(1.))
                                .border_color(rgb(HAIRLINE))
                                .justify_end()
                                .gap(px(space::S8))
                                .child(
                                    Button::new("cancel-repo")
                                        .outline()
                                        .small()
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.dismiss_overlays(cx);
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

        let gen = self.overlay_anim_gen;
        Some(
            div()
                .id("overlay-backdrop")
                .test_support()
                .absolute()
                .inset_0()
                .bg(scrim())
                .flex()
                .items_center()
                .justify_center()
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                        cx.stop_propagation();
                        this.dismiss_overlays(cx);
                    }
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.dismiss_overlays(cx);
                }))
                .child(
                    v_flex()
                        .id("overlay-card")
                        .test_support()
                        .track_focus(&self.overlay_focus)
                        .w(px(width))
                        .rounded(px(radius::MODAL))
                        .bg(rgb(CANVAS))
                        .border(px(1.))
                        .border_color(rgb(HAIRLINE))
                        .shadow(elevation::modal())
                        .p(px(space::S8))
                        .gap(px(space::S10))
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape"
                                && !event.keystroke.modifiers.modified()
                            {
                                cx.stop_propagation();
                                this.dismiss_overlays(cx);
                            }
                        }))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            h_flex()
                                .px(px(space::S10))
                                .pt(px(space::S8))
                                .pb(px(space::S4))
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(font::TITLE))
                                        .line_height(relative(1.35))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(INK))
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .id("overlay-close")
                                        .test_support()
                                        .focusable()
                                        .tab_stop(true)
                                        .size(px(26.))
                                        .rounded(px(MODAL_ROW_RADIUS))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(rgb(MUTED))
                                        .hover(|style| style.bg(rgb(SUBTLE)).text_color(rgb(INK)))
                                        .active(|style| {
                                            style.bg(rgb(ACTIVE_SURFACE)).text_color(rgb(INK))
                                        })
                                        .focus(|style| style.shadow(focus_halo()))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.dismiss_overlays(cx);
                                        }))
                                        .child(Icon::new(IconName::Close).with_size(px(14.))),
                                ),
                        )
                        .child(
                            v_flex()
                                .id("overlay-body")
                                .max_h(px(560.))
                                .overflow_y_scroll()
                                .child(body),
                        )
                        .with_animation(
                            ElementId::Name(format!("overlay-card-anim-{gen}").into()),
                            motion::smooth_anim(),
                            |el, delta| {
                                let lift = if is_reduce_motion() {
                                    0.0
                                } else {
                                    (1.0 - delta) * space::S12
                                };
                                el.opacity((0.3 + 0.7 * delta).clamp(0.0, 1.0)).mt(px(lift))
                            },
                        ),
                )
                .with_animation(
                    ElementId::Name(format!("overlay-scrim-anim-{gen}").into()),
                    motion::fade_anim(),
                    |el, delta| el.opacity((0.25 + 0.75 * delta).clamp(0.0, 1.0)),
                )
                .into_any_element(),
        )
    }
}
