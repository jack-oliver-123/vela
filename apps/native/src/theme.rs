//! Vela 设计令牌：颜色、圆角与动效的唯一真源，严格对齐 `DESIGN.md`。
//!
//! 颜色分两层：本模块的 `u32` 常量是唯一真源，[`rgb`] 负责浅色到深色的映射。
//! 业务代码只允许经 `rgb(TOKEN)` 取色，禁止再散写裸色号。

use gpui_kit::Rgba;

thread_local! {
    pub static DARK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// 表面与层级（DESIGN.md §2.1）
pub const CANVAS: u32 = 0xFFFFFF;
pub const SIDEBAR: u32 = 0xF7F7F6;
pub const TITLEBAR: u32 = 0xFAFAF9;
pub const SUBTLE: u32 = 0xF2F1EE;
pub const APPROVAL_BG: u32 = 0xFDF8F0;
pub const HAIRLINE: u32 = 0xE8E6E1;
pub const APPROVAL_BORDER: u32 = 0xF2D9B1;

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

/// 浅色令牌到深色令牌的映射；未登记的色值原样返回。
pub fn rgb(color: u32) -> Rgba {
    gpui_kit::rgb(if DARK.get() {
        match color {
            INK => 0xF2F1EE,
            SECONDARY => 0xC8C5BE,
            MUTED => 0xB3AFA6,
            HAIRLINE => 0x44413C,
            SIDEBAR | TITLEBAR => 0x252422,
            SUBTLE | 0xECEAE6 => 0x34322F,
            CANVAS => 0x1B1A19,
            APPROVAL_BG | 0xFFF4DD => 0x423521,
            APPROVAL_BORDER => 0x806031,
            AMBER => 0xF5B765,
            BLUE => 0xABA5FF,
            CYAN => 0x71D6E4,
            GREEN | 0x166534 => 0x72D6AB,
            0xECFDF5 | 0xF0FDF4 => 0x193B2D,
            RED | 0x9F1239 | 0xA61B3B => 0xFF98A9,
            0xF5C2CC => 0x80434F,
            0xFFF1F2 | 0xFFF7F8 => 0x40252A,
            _ => color,
        }
    } else {
        color
    })
}

/// 圆角（DESIGN.md §4）。
pub mod radius {
    /// 按钮、输入框等小控件。
    pub const CONTROL: f32 = 8.;
    /// 卡片与审批块。
    pub const CARD: f32 = 12.;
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
    pub const S26: f32 = 26.;
    pub const S28: f32 = 28.;
    pub const S40: f32 = 40.;
    pub const S90: f32 = 90.;
}

/// 字号标尺（DESIGN.md §3）。
///
/// 仅收口文档认可的规范档位；半像素值属历史漂移，待逐处核对定稿后再归并。
pub mod font {
    /// 元信息、时间戳。
    pub const META: f32 = 12.;
    /// 侧栏列表、徽章、表单标签。
    pub const LABEL: f32 = 13.;
    /// 对话正文与文档。
    pub const BODY: f32 = 14.;
}

/// 动效（DESIGN.md §5：过渡限制在 120ms–280ms 的 `ease-out`，
/// 仅 `WORKING` 状态点允许缓慢低幅呼吸）。
pub mod motion {
    use std::time::Duration;

    /// 执行中状态点的呼吸周期。
    pub const BREATHE: Duration = Duration::from_millis(1800);
}
