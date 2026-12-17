//! Vela 设计令牌：颜色、圆角、排版、阴影与动效的唯一真源，严格对齐 `DESIGN.md` 与 Apple Design 原则。
//!
//! 颜色分两层：本模块的 `u32` 常量是唯一真源，[`rgb`] 负责浅色到深色的映射。
//! 业务代码只允许经 `rgb(TOKEN)` 取色，禁止再散写裸色号。

use gpui_kit::{
    linear_color_stop, linear_gradient, point, px, rgba, Animation, Background, BoxShadow, Rgba,
    SpringAnimation, SpringConfig, SpringPlayback, SpringTarget,
};

thread_local! {
    pub static DARK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub static WINDOW_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    pub static REDUCE_MOTION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 当前是否处于深色模式。
#[allow(dead_code)]
pub fn is_dark() -> bool {
    DARK.get()
}

/// 当前宿主窗口是否处于系统激活状态（失焦时用于褪色收敛高亮与焦点环）。
#[allow(dead_code)]
pub fn is_window_active() -> bool {
    WINDOW_ACTIVE.get()
}

/// 当前是否启用减弱动态（自动将弹簧位移/弹性降级为 150ms 无过冲淡入淡出）。
#[allow(dead_code)]
pub fn is_reduce_motion() -> bool {
    REDUCE_MOTION.get()
}

// 表面与层级（DESIGN.md §2.1）
pub const CANVAS: u32 = 0xFFFFFF;
pub const SIDEBAR: u32 = 0xF7F7F6;
pub const TITLEBAR: u32 = 0xFAFAF9;
pub const SUBTLE: u32 = 0xF2F1EE;
pub const ACTIVE_SURFACE: u32 = 0xECEAE6;
pub const APPROVAL_BG: u32 = 0xFDF8F0;
pub const HAIRLINE: u32 = 0xE8E6E1;
pub const HAIRLINE_STRONG: u32 = 0xD8D5CE;
pub const APPROVAL_BORDER: u32 = 0xF2D9B1;
/// 浅色模式 1px 内高光色（`rgba(255, 255, 255, 0.72)`，DESIGN.md §2.1）。
#[allow(dead_code)]
pub const SPECULAR_EDGE: u32 = 0xFFFFFFB8;
/// 深色模式 1px 内高光色（`rgba(255, 255, 255, 0.10)`，DESIGN.md §2.1）。
#[allow(dead_code)]
pub const SPECULAR_EDGE_DARK: u32 = 0xFFFFFF1A;

// 文本与主操作（DESIGN.md §2.2）
pub const INK: u32 = 0x1F1E1C;
pub const SECONDARY: u32 = 0x6B6862;
pub const MUTED: u32 = 0x9C9890;

// 状态语义色（DESIGN.md §2.3）
pub const AMBER: u32 = 0xD97706;
pub const BLUE: u32 = 0x4F46E5;
pub const CYAN: u32 = 0x0891B2;
pub const GREEN: u32 = 0x059669;
pub const RED: u32 = 0xE11D48;
pub const SLEEPING: u32 = 0x8C8881;

// 状态与 Diff 语义浅底色 / 边框 / 高对比文本
pub const GREEN_BG: u32 = 0xECFDF5;
pub const GREEN_SOFT: u32 = 0xF2F8F5;
pub const GREEN_BORDER: u32 = 0xBBE5D3;
pub const GREEN_TEXT: u32 = 0x166534;

pub const RED_BG: u32 = 0xFFF1F2;
pub const RED_SOFT: u32 = 0xFFF7F8;
pub const RED_BORDER: u32 = 0xF5C2CC;
pub const RED_TEXT: u32 = 0xA61B3B;

pub const CYAN_BG: u32 = 0xECFEFF;

pub const DIFF_ADD_BG: u32 = 0xF0FDF4;
pub const DIFF_DEL_BG: u32 = 0xFFF1F2;
pub const DIFF_SELECTED_BG: u32 = 0xFFF4DD;
pub const DIFF_HUNK_BG: u32 = 0xF5F4F0;
pub const DIFF_DEL_TEXT: u32 = 0x9F1239;

/// 浅色令牌到深色令牌的映射；未登记的色值原样返回。
pub fn rgb(color: u32) -> Rgba {
    gpui_kit::rgb(if DARK.get() {
        match color {
            INK => 0xF2F1EE,
            SECONDARY => 0xC8C5BE,
            MUTED => 0x9E9A92,
            HAIRLINE => 0x3D3A36,
            HAIRLINE_STRONG => 0x524E48,
            SIDEBAR | TITLEBAR => 0x22211F,
            SUBTLE => 0x2F2D2A,
            ACTIVE_SURFACE => 0x3A3733,
            CANVAS => 0x1A1918,
            APPROVAL_BG | DIFF_SELECTED_BG => 0x3D311E,
            APPROVAL_BORDER => 0x7A5C2E,
            AMBER => 0xF5B765,
            BLUE => 0xABA5FF,
            CYAN => 0x71D6E4,
            CYAN_BG => 0x1B353B,
            GREEN | GREEN_TEXT => 0x72D6AB,
            GREEN_BG | GREEN_SOFT | DIFF_ADD_BG => 0x183328,
            GREEN_BORDER => 0x2B5B47,
            RED | RED_TEXT | DIFF_DEL_TEXT => 0xFF98A9,
            RED_BORDER => 0x783C48,
            RED_BG | RED_SOFT => 0x3B2227,
            DIFF_HUNK_BG => 0x272523,
            SLEEPING => 0x9A968E,
            _ => color,
        }
    } else {
        color
    })
}

/// 遮罩与关闭按钮等需要透明度的辅助色。
pub fn scrim() -> Rgba {
    if DARK.get() {
        rgba(0x00000070)
    } else {
        rgba(0x1F1E1C42)
    }
}

/// 为任意语义令牌色叠加透明度，避免业务代码散写带 alpha 的裸色号。
#[allow(dead_code)]
pub fn surface_tint(color: u32, alpha: f32) -> Rgba {
    let mut base = rgb(color);
    base.a = alpha.clamp(0.0, 1.0);
    base
}

/// 悬浮层与滑块顶部/全周 1px 内高光色（自动适配浅色/深色模式）。
pub fn specular_edge() -> Rgba {
    if DARK.get() {
        rgba(SPECULAR_EDGE_DARK)
    } else {
        rgba(SPECULAR_EDGE)
    }
}

/// 顶部 1px 光学内高光（模拟顶光掠过物理边缘，适用于滑块、悬浮栏、卡片与胶囊）。
pub fn specular_top() -> BoxShadow {
    BoxShadow {
        color: specular_edge().into(),
        offset: point(px(0.), px(1.)),
        blur_radius: px(0.),
        spread_radius: px(0.),
        inset: true,
    }
}

/// 全周极细 1px 光学内高光环（适用于模态弹层、命令面板与悬浮输入框）。
pub fn specular_ring() -> BoxShadow {
    let color = if DARK.get() {
        rgba(0xFFFFFF16)
    } else {
        rgba(0xFFFFFF99)
    };
    BoxShadow {
        color: color.into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(1.),
        inset: true,
    }
}

/// 深炭黑悬浮胶囊（如 Diff 批注浮出胶囊）专用的柔和顶部 1px 内高光。
#[allow(dead_code)]
pub fn specular_on_ink() -> BoxShadow {
    let color = if DARK.get() {
        rgba(0x1A191833)
    } else {
        rgba(0xFFFFFF29)
    };
    BoxShadow {
        color: color.into(),
        offset: point(px(0.), px(1.)),
        blur_radius: px(0.),
        spread_radius: px(0.),
        inset: true,
    }
}

/// 键盘焦点环基础色；窗口失焦时自动透明（DESIGN.md §2.1 & §5.2）。
#[allow(dead_code)]
pub fn focus_halo_color() -> Rgba {
    if !WINDOW_ACTIVE.get() {
        return rgba(0x00000000);
    }
    if DARK.get() {
        rgba(0xABA5FF80)
    } else {
        rgba(0x4F46E570)
    }
}

/// 连续胶囊焦点环阴影（贴合控件圆角；窗口失焦时自动隐去）。
#[allow(dead_code)]
pub fn focus_halo() -> Vec<BoxShadow> {
    if !WINDOW_ACTIVE.get() {
        return Vec::new();
    }
    let (inner, outer) = if DARK.get() {
        (rgba(0xABA5FF80), rgba(0xABA5FF42))
    } else {
        (rgba(0x4F46E570), rgba(0x4F46E538))
    };
    vec![
        BoxShadow {
            color: inner.into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: false,
        },
        BoxShadow {
            color: outer.into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(2.),
            spread_radius: px(3.),
            inset: false,
        },
    ]
}

/// 失焦感知的侧栏/列表内缩胶囊选中底色（窗口激活时压实，失焦时柔和收敛）。
#[allow(dead_code)]
pub fn selection_bg() -> Rgba {
    if WINDOW_ACTIVE.get() {
        rgb(ACTIVE_SURFACE)
    } else if DARK.get() {
        gpui_kit::rgb(0x2C2A27)
    } else {
        gpui_kit::rgb(0xF1F0ED)
    }
}

/// 失焦感知的语义强调色（窗口激活时全饱和；失焦时向等亮度中性灰温和褪色 58%）。
#[allow(dead_code)]
pub fn accent_muted(color: u32) -> Rgba {
    let base = rgb(color);
    if WINDOW_ACTIVE.get() {
        return base;
    }
    let luma = 0.299 * base.r + 0.587 * base.g + 0.114 * base.b;
    let factor = 0.58;
    Rgba {
        r: base.r + (luma - base.r) * factor,
        g: base.g + (luma - base.g) * factor,
        b: base.b + (luma - base.b) * factor,
        a: base.a,
    }
}

/// 失焦感知的顶栏/外框文字前景色（忠实遵循 macOS 非激活窗口标题栏退让礼仪）。
#[allow(dead_code)]
pub fn chrome_fg(color: u32) -> Rgba {
    if WINDOW_ACTIVE.get() {
        return rgb(color);
    }
    match color {
        INK => rgb(SECONDARY),
        SECONDARY => rgb(MUTED),
        _ => rgb(color),
    }
}

/// 顶部柔和滚动边缘渐隐背景（用于顶栏/吸顶头下方的轻薄过渡条，替代生硬黑线）。
#[allow(dead_code)]
pub fn scroll_edge_top() -> Background {
    let edge = if DARK.get() {
        rgba(0x00000038)
    } else {
        rgba(0x1F1E1C10)
    };
    linear_gradient(
        180.,
        linear_color_stop(edge, 0.),
        linear_color_stop(rgba(0x00000000), 1.),
    )
}

/// 底部柔和滚动边缘渐隐背景（用于悬浮输入框/底栏上方的轻薄过渡条）。
#[allow(dead_code)]
pub fn scroll_edge_bottom() -> Background {
    let edge = if DARK.get() {
        rgba(0x00000038)
    } else {
        rgba(0x1F1E1C10)
    };
    linear_gradient(
        0.,
        linear_color_stop(edge, 0.),
        linear_color_stop(rgba(0x00000000), 1.),
    )
}

/// 顶部吸顶栏轻量光学底影（用于需要柔和分离而不额外叠层的顶栏/标签头）。
#[allow(dead_code)]
pub fn scroll_edge_shadow_top() -> Vec<BoxShadow> {
    let color = if DARK.get() {
        rgba(0x00000030)
    } else {
        rgba(0x1F1E1C0D)
    };
    vec![BoxShadow {
        color: color.into(),
        offset: point(px(0.), px(2.)),
        blur_radius: px(6.),
        spread_radius: px(0.),
        inset: false,
    }]
}

/// 底部悬浮区轻量光学顶影。
#[allow(dead_code)]
pub fn scroll_edge_shadow_bottom() -> Vec<BoxShadow> {
    let color = if DARK.get() {
        rgba(0x00000030)
    } else {
        rgba(0x1F1E1C0D)
    };
    vec![BoxShadow {
        color: color.into(),
        offset: point(px(0.), px(-2.)),
        blur_radius: px(6.),
        spread_radius: px(0.),
        inset: false,
    }]
}

/// 圆角标尺与同心圆角法则（DESIGN.md §4）。
pub mod radius {
    /// 微型徽章与键帽。
    pub const CHIP: f32 = 6.;
    /// 按钮、输入框、列表行等小控件。
    pub const CONTROL: f32 = 8.;
    /// 分段切换底槽（配 `space::S3` 内边距 → 滑块 `7px` 同心圆角）。
    #[allow(dead_code)]
    pub const SEGMENT_TROUGH: f32 = 10.;
    /// 分段切换激活滑块（`concentric(SEGMENT_TROUGH, space::S3)`）。
    #[allow(dead_code)]
    pub const SEGMENT_THUMB: f32 = 7.;
    /// 卡片与审批块。
    pub const CARD: f32 = 12.;
    /// 悬浮输入框。
    pub const COMPOSER: f32 = 14.;
    /// 弹窗与命令面板。
    pub const MODAL: f32 = 16.;
    /// 胶囊圆角。
    pub const PILL: f32 = 9999.;

    /// Apple 同心圆角公式：`R_inner = max(R_outer - padding, 0)`。
    #[allow(dead_code)]
    pub const fn concentric(outer: f32, padding: f32) -> f32 {
        let inner = outer - padding;
        if inner > 0.0 {
            inner
        } else {
            0.0
        }
    }
}

/// 间距标尺：内边距、外边距与间距允许的取值（DESIGN.md §4）。
///
/// 命名即像素值，新增间距必须先在此登记，避免再出现不成节奏的字面量。
pub mod space {
    pub const S2: f32 = 2.;
    pub const S3: f32 = 3.;
    pub const S4: f32 = 4.;
    pub const S5: f32 = 5.;
    pub const S6: f32 = 6.;
    pub const S7: f32 = 7.;
    pub const S8: f32 = 8.;
    pub const S9: f32 = 9.;
    pub const S10: f32 = 10.;
    pub const S12: f32 = 12.;
    pub const S14: f32 = 14.;
    pub const S16: f32 = 16.;
    pub const S18: f32 = 18.;
    pub const S20: f32 = 20.;
    pub const S22: f32 = 22.;
    pub const S24: f32 = 24.;
    pub const S28: f32 = 28.;
    pub const S32: f32 = 32.;
    pub const S48: f32 = 48.;
}

/// 字号标尺（DESIGN.md §3 & Apple Design §15 光学阶梯）。
pub mod font {
    /// 辅助角标、快捷键徽标、时间戳。
    pub const MICRO: f32 = 11.;
    /// 内联工具折叠行、元信息、次级提示。
    pub const META: f32 = 12.;
    /// 侧栏列表、徽章、表单标签、代码块。
    pub const LABEL: f32 = 13.;
    /// 对话正文与文档。
    pub const BODY: f32 = 14.;
    /// 页面 / 弹窗 / 审批卡片主标题。
    pub const TITLE: f32 = 16.;
    /// 欢迎空态主视觉标题。
    pub const HERO: f32 = 28.;
}

/// 三档光学阴影与内高光层级（DESIGN.md §4：双层环境+主光阴影 + `SPECULAR_EDGE` 内高光）。
pub mod elevation {
    use super::*;

    /// 纯顶部 1px 光学内高光（无外投阴影，适用于审批卡片、快捷键键帽与侧栏选中胶囊）。
    #[allow(dead_code)]
    pub fn specular() -> Vec<BoxShadow> {
        vec![specular_top()]
    }

    /// 分段切换激活滑块的微抬升（主影 + 贴合暗影 + 顶部内高光）。
    pub fn segment() -> Vec<BoxShadow> {
        let (key, contact) = if DARK.get() {
            (rgba(0x00000042), rgba(0x00000028))
        } else {
            (rgba(0x1F1E1C14), rgba(0x1F1E1C0A))
        };
        vec![
            BoxShadow {
                color: key.into(),
                offset: point(px(0.), px(1.)),
                blur_radius: px(2.),
                spread_radius: px(0.),
                inset: false,
            },
            BoxShadow {
                color: contact.into(),
                offset: point(px(0.), px(0.5)),
                blur_radius: px(1.),
                spread_radius: px(0.),
                inset: false,
            },
            specular_top(),
        ]
    }

    /// 悬浮输入框与浮出面板（DESIGN.md §4: 双层环境+主光影 + 内高光，不叠加 `scrim()`）。
    pub fn floating() -> Vec<BoxShadow> {
        let (key, ambient) = if DARK.get() {
            (rgba(0x00000054), rgba(0x00000030))
        } else {
            (rgba(0x1F1E1C10), rgba(0x1F1E1C0A))
        };
        vec![
            BoxShadow {
                color: key.into(),
                offset: point(px(0.), px(4.)),
                blur_radius: px(16.),
                spread_radius: px(0.),
                inset: false,
            },
            BoxShadow {
                color: ambient.into(),
                offset: point(px(0.), px(1.)),
                blur_radius: px(3.),
                spread_radius: px(0.),
                inset: false,
            },
            specular_ring(),
            specular_top(),
        ]
    }

    /// 深炭黑悬浮胶囊阴影（如 Diff 批注浮出胶囊：双层柔影 + 深底专用顶部内高光）。
    #[allow(dead_code)]
    pub fn floating_ink() -> Vec<BoxShadow> {
        let (key, ambient) = if DARK.get() {
            (rgba(0x0000005C), rgba(0x00000034))
        } else {
            (rgba(0x1F1E1C24), rgba(0x1F1E1C12))
        };
        vec![
            BoxShadow {
                color: key.into(),
                offset: point(px(0.), px(6.)),
                blur_radius: px(18.),
                spread_radius: px(-2.),
                inset: false,
            },
            BoxShadow {
                color: ambient.into(),
                offset: point(px(0.), px(1.)),
                blur_radius: px(4.),
                spread_radius: px(0.),
                inset: false,
            },
            specular_on_ink(),
        ]
    }

    /// 模态弹层与命令面板（略厚于悬浮卡片 + 全周/顶部内高光，搭配 `scrim()` 聚焦）。
    pub fn modal() -> Vec<BoxShadow> {
        let (primary, ambient) = if DARK.get() {
            (rgba(0x0000007A), rgba(0x0000003C))
        } else {
            (rgba(0x1F1E1C1C), rgba(0x1F1E1C0B))
        };
        vec![
            BoxShadow {
                color: primary.into(),
                offset: point(px(0.), px(12.)),
                blur_radius: px(32.),
                spread_radius: px(-4.),
                inset: false,
            },
            BoxShadow {
                color: ambient.into(),
                offset: point(px(0.), px(2.)),
                blur_radius: px(8.),
                spread_radius: px(0.),
                inset: false,
            },
            specular_ring(),
            specular_top(),
        ]
    }
}

/// Apple 物理弹簧动效体系（DESIGN.md §5.1 & WWDC23 *Animate with Springs*）。
///
/// 提供两套互补用法：
/// 1. 基于阻尼谐振子解析解的 `Animation` 构造器（[`smooth_anim`] / [`snappy_anim`] / [`fast_anim`] / [`fade_anim`]），
///    直接搭配 GPUI `.with_animation(...)` 使用。
/// 2. 基于 GPUI 原生状态弹簧（[`SpringConfig`] / [`SpringAnimation`]）的可打断速度继承构造器
///    （[`smooth_spring`] / [`snappy_spring`]），直接搭配 `.with_spring(...)` 使用。
///
/// 弹性系数硬性限制在 `<= 0.20`（`DESIGN.md` & `AGENTS.md` 红线，禁止卡通大回弹）；
/// 启用 [`REDUCE_MOTION`] 时自动降级为 150ms 无过冲淡入淡出。
pub mod motion {
    use super::*;
    use std::f32::consts::TAU;
    use std::time::Duration;

    pub use super::REDUCE_MOTION;

    /// 默认临界阻尼过渡时长（侧栏收展、面板/视图切换、工具展开、弹层进出）。
    #[allow(dead_code)]
    pub const SMOOTH_DURATION: Duration = Duration::from_millis(340);
    /// 轻触感交互过渡时长（分段滑块、箭头旋转、悬浮审查胶囊弹出）。
    #[allow(dead_code)]
    pub const SNAPPY_DURATION: Duration = Duration::from_millis(260);
    /// 轻量微交互过渡时长（悬停/标签切换/提示条）。
    #[allow(dead_code)]
    pub const FAST_DURATION: Duration = Duration::from_millis(160);
    /// 系统启用「减弱动态」时的交叉淡化降级时长。
    #[allow(dead_code)]
    pub const REDUCE_FADE: Duration = Duration::from_millis(150);
    /// 执行中（`WORKING`）状态点的低频呼吸周期（避开 ~5s / 0.2 Hz 易晕频段）。
    pub const BREATHE: Duration = Duration::from_millis(1800);
    /// `snappy` 预设弹性系数（`ζ = 0.86`，约 0.5% 极轻物理落位回弹）。
    pub const SNAPPY_BOUNCE: f32 = 0.14;
    /// Vela 允许的最大弹性系数上限（`DESIGN.md` & `AGENTS.md` 硬红线）。
    pub const MAX_BOUNCE: f32 = 0.20;

    /// 无过冲平滑三次缓出（用于纯透明度交叉淡化与减弱动态降级）。
    #[allow(dead_code)]
    pub fn fade(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let inv = 1.0 - t;
        1.0 - inv * inv * inv
    }

    /// 阻尼谐振子解析求值：`t ∈ [0, 1]`，按 Apple WWDC23 `bounce` 映射阻尼比 `ζ`。
    fn eval_spring(t: f32, bounce: f32) -> f32 {
        if t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }
        if REDUCE_MOTION.get() {
            return fade(t);
        }

        let b = bounce.clamp(-0.95, MAX_BOUNCE);
        let zeta = if b >= 0.0 { 1.0 - b } else { 1.0 / (1.0 + b) };
        // 目标衰减包络 e^-8 ≈ 0.00034，确保 t = 1.0 时已自然收敛。
        const DECAY_TARGET: f32 = 8.0;

        if (zeta - 1.0).abs() < 1e-4 {
            // 临界阻尼：x(u) = 1 - e^(-w u) * (1 + w u)，零过冲。
            let w = DECAY_TARGET;
            let raw = |u: f32| 1.0 - (-w * u).exp() * (1.0 + w * u);
            let end = raw(1.0);
            (raw(t) / end).clamp(0.0, 1.0)
        } else if zeta < 1.0 {
            // 欠阻尼：x(u) = 1 - e^(-ζ w u) * (cos(w_d u) + (ζ / sqrt(1 - ζ^2)) * sin(w_d u))。
            let w = DECAY_TARGET / zeta;
            let decay = DECAY_TARGET;
            let wd = w * (1.0 - zeta * zeta).sqrt();
            let ratio = decay / wd;
            let raw = |u: f32| {
                let env = (-decay * u).exp();
                let (sin_v, cos_v) = (wd * u).sin_cos();
                1.0 - env * (cos_v + ratio * sin_v)
            };
            let end_err = 1.0 - raw(1.0);
            raw(t) + end_err * t * t * t
        } else {
            // 过阻尼：双指数收敛，零过冲。
            let root = (zeta * zeta - 1.0).sqrt();
            let slow = zeta - root;
            let w = DECAY_TARGET / slow;
            let r1 = w * slow;
            let r2 = w * (zeta + root);
            let raw = |u: f32| 1.0 - (r2 * (-r1 * u).exp() - r1 * (-r2 * u).exp()) / (r2 - r1);
            let end = raw(1.0);
            (raw(t) / end).clamp(0.0, 1.0)
        }
    }

    /// 临界阻尼弹簧缓动（`bounce = 0.0`，零过冲、丝滑减速落位）。
    #[allow(dead_code)]
    pub fn smooth(t: f32) -> f32 {
        eval_spring(t, 0.0)
    }

    /// 轻触感欠阻尼弹簧缓动（`bounce = 0.14`，极轻物理落位回弹）。
    #[allow(dead_code)]
    pub fn snappy(t: f32) -> f32 {
        eval_spring(t, SNAPPY_BOUNCE)
    }

    /// 按 Apple WWDC23 `bounce` 参数构造物理弹簧缓动闭包（硬限 `<= MAX_BOUNCE`）。
    #[allow(dead_code)]
    pub fn spring(bounce: f32) -> impl Fn(f32) -> f32 {
        let clamped = bounce.clamp(-0.95, MAX_BOUNCE);
        move |t| eval_spring(t, clamped)
    }

    /// 临界阻尼 `Animation` 预设（340ms `smooth`；减弱动态时降级为 150ms `fade`）。
    #[allow(dead_code)]
    pub fn smooth_anim() -> Animation {
        if REDUCE_MOTION.get() {
            fade_anim()
        } else {
            Animation::new(SMOOTH_DURATION).with_easing(smooth)
        }
    }

    /// 轻触感 `Animation` 预设（260ms `snappy`；减弱动态时降级为 150ms `fade`）。
    #[allow(dead_code)]
    pub fn snappy_anim() -> Animation {
        if REDUCE_MOTION.get() {
            fade_anim()
        } else {
            Animation::new(SNAPPY_DURATION).with_easing(snappy)
        }
    }

    /// 轻量微交互 `Animation` 预设（160ms `smooth`；减弱动态时降级为 150ms `fade`）。
    #[allow(dead_code)]
    pub fn fast_anim() -> Animation {
        if REDUCE_MOTION.get() {
            fade_anim()
        } else {
            Animation::new(FAST_DURATION).with_easing(smooth)
        }
    }

    /// 150ms 无过冲不透明度交叉淡化 `Animation` 预设。
    #[allow(dead_code)]
    pub fn fade_anim() -> Animation {
        Animation::new(REDUCE_FADE).with_easing(fade)
    }

    /// 按 Apple WWDC23 `(duration, bounce)` 公式构造 GPUI 原生状态弹簧参数。
    ///
    /// `ω₀ = 2π / duration`，`stiffness = ω₀²`，`damping = 2 ζ ω₀`，`mass = 1.0`。
    #[allow(dead_code)]
    pub fn spring_config(duration: Duration, bounce: f32) -> SpringConfig {
        let secs = duration.as_secs_f32().max(0.05);
        let b = bounce.clamp(-0.95, MAX_BOUNCE);
        let zeta = if b >= 0.0 { 1.0 - b } else { 1.0 / (1.0 + b) };
        let omega = TAU / secs;
        SpringConfig::new(omega * omega, 2.0 * zeta * omega, 1.0)
    }

    /// `smooth` 临界阻尼原生状态弹簧配置（340ms, `bounce = 0.0`）。
    #[allow(dead_code)]
    pub fn smooth_config() -> SpringConfig {
        spring_config(SMOOTH_DURATION, 0.0)
    }

    /// `snappy` 轻触感原生状态弹簧配置（260ms, `bounce = 0.14`）。
    #[allow(dead_code)]
    pub fn snappy_config() -> SpringConfig {
        spring_config(SNAPPY_DURATION, SNAPPY_BOUNCE)
    }

    /// 构造可随时打断、速度继承的 `smooth` 原生状态弹簧（搭配 `.with_spring(...)`）。
    #[allow(dead_code)]
    pub fn smooth_spring<T: SpringTarget>(target: T) -> SpringAnimation<T> {
        let anim = SpringAnimation::new(smooth_config()).to(target);
        if REDUCE_MOTION.get() {
            anim.playback(SpringPlayback::Completed)
        } else {
            anim
        }
    }

    /// 构造可随时打断、速度继承的 `snappy` 原生状态弹簧（搭配 `.with_spring(...)`）。
    #[allow(dead_code)]
    pub fn snappy_spring<T: SpringTarget>(target: T) -> SpringAnimation<T> {
        let anim = SpringAnimation::new(snappy_config()).to(target);
        if REDUCE_MOTION.get() {
            anim.playback(SpringPlayback::Completed)
        } else {
            anim
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_spring_is_monotonic_without_overshoot() {
        REDUCE_MOTION.set(false);
        assert_eq!(motion::smooth(0.0), 0.0);
        assert_eq!(motion::smooth(1.0), 1.0);
        let mut prev = 0.0;
        for step in 1..=100 {
            let t = step as f32 / 100.0;
            let value = motion::smooth(t);
            assert!(
                value >= prev && value <= 1.0,
                "smooth({t}) = {value} broke monotonicity (prev = {prev})"
            );
            prev = value;
        }
        assert!(
            motion::smooth(0.5) > 0.85,
            "critically damped spring should settle briskly"
        );
    }

    #[test]
    fn snappy_spring_has_subtle_physical_overshoot_within_bounds() {
        REDUCE_MOTION.set(false);
        assert_eq!(motion::snappy(0.0), 0.0);
        assert_eq!(motion::snappy(1.0), 1.0);
        let max_val = (0..=200)
            .map(|i| motion::snappy(i as f32 / 200.0))
            .fold(0.0_f32, f32::max);
        assert!(
            max_val > 1.0 && max_val < 1.03,
            "snappy peak {max_val} should have subtle physical overshoot (< 3%)"
        );
    }

    #[test]
    fn spring_clamps_cartoonish_bounce_and_respects_reduce_motion() {
        REDUCE_MOTION.set(false);
        let clamped = motion::spring(0.85);
        let peak = (0..=200)
            .map(|i| clamped(i as f32 / 200.0))
            .fold(0.0_f32, f32::max);
        assert!(
            peak < 1.03,
            "excessive bounce must be clamped to MAX_BOUNCE: peak={peak}"
        );

        let overdamped = motion::spring(-0.35);
        for step in 0..=100 {
            let v = overdamped(step as f32 / 100.0);
            assert!(
                (0.0..=1.0).contains(&v),
                "overdamped must stay in [0,1]: {v}"
            );
        }

        REDUCE_MOTION.set(true);
        for step in 0..=100 {
            let t = step as f32 / 100.0;
            assert!(motion::snappy(t) <= 1.0);
            assert_eq!(motion::snappy(t), motion::fade(t));
        }
        assert_eq!(motion::smooth_anim().duration, motion::REDUCE_FADE);
        assert_eq!(motion::snappy_anim().duration, motion::REDUCE_FADE);
        REDUCE_MOTION.set(false);
    }

    #[test]
    fn spring_config_matches_apple_wwdc23_canonical_parameters() {
        let smooth_cfg = motion::smooth_config();
        let (omega, zeta) = smooth_cfg.canonical();
        assert!((zeta - 1.0).abs() < 1e-4, "smooth zeta={zeta}");
        assert!((omega - std::f32::consts::TAU / 0.34).abs() < 1e-3);

        let snappy_cfg = motion::snappy_config();
        let (_, snappy_zeta) = snappy_cfg.canonical();
        assert!(
            (snappy_zeta - (1.0 - motion::SNAPPY_BOUNCE)).abs() < 1e-4,
            "snappy zeta={snappy_zeta}"
        );
    }

    #[test]
    fn concentric_radius_and_window_active_materials_behave_consistently() {
        assert_eq!(
            radius::concentric(radius::MODAL, space::S8),
            radius::CONTROL
        );
        assert_eq!(
            radius::concentric(radius::SEGMENT_TROUGH, space::S3),
            radius::SEGMENT_THUMB
        );
        assert_eq!(radius::concentric(radius::CHIP, space::S10), 0.0);

        DARK.set(false);
        WINDOW_ACTIVE.set(true);
        assert_eq!(focus_halo().len(), 2);
        assert_eq!(selection_bg(), rgb(ACTIVE_SURFACE));
        assert_eq!(accent_muted(AMBER), rgb(AMBER));
        assert_eq!(chrome_fg(INK), rgb(INK));

        WINDOW_ACTIVE.set(false);
        assert!(focus_halo().is_empty());
        assert_eq!(focus_halo_color().a, 0.0);
        assert_ne!(selection_bg(), rgb(ACTIVE_SURFACE));
        assert_ne!(accent_muted(AMBER), rgb(AMBER));
        assert_eq!(chrome_fg(INK), rgb(SECONDARY));
        WINDOW_ACTIVE.set(true);

        for dark in [false, true] {
            DARK.set(dark);
            assert!(elevation::segment().iter().any(|s| s.inset));
            assert!(elevation::floating().iter().any(|s| s.inset));
            assert!(elevation::floating_ink().iter().any(|s| s.inset));
            assert!(elevation::modal().iter().any(|s| s.inset));
        }
        DARK.set(false);
    }
}
