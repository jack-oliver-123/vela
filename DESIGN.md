# DESIGN.md — Vela Design System

> **适用对象**：Vela 前端研发与 AI Coding Agent（Vue 3 + `shadcn-vue` + Tailwind CSS + Windows 11 Tauri 2）。
>
> **使用方式**：凡涉及页面、组件、样式、动效或空态/报错态开发，必须严格遵循本文件的 Token 与禁忌清单。

## 1. 设计哲学与视觉气质

* **核心气质**：**纸感温润极简（Warm Paper-White Minimalism）**——借鉴 Alma 的克制阅读体验，把所有视觉噪音压到最低，让用户的注意力只停留在**对话内容、代码 Diff 与需要审批的决策点**。

* **平台语境**：Windows 11 桌面端优先（WebView2 + 浏览器同源），在 100% / 125% / 150% / 200% DPI 缩放下保持 `1px` 细线、文字与图标锐利。

* **唯一高饱和区**：全站背景与中性文本严格控制在暖纸白与暖炭灰光谱内，**仅任务状态语义色与待审批卡片允许出现彩色**。

* **品牌标识（Logo 04）**：暖炭灰（`#2C2A28`）与浅石灰（`#A8A49E`）构成的折面几何 `V` 徽标，严禁使用帆船、渐变霓虹或立体发光图标。

## 2. 色彩系统（Light Mode First）

所有颜色统一映射为 CSS 变量并在 Tailwind / `shadcn-vue` 中通过语义 Token 引用，禁止在业务组件里散写硬编码色值。

> 原生主线（`apps/native`，GPUI）的令牌实现在 `apps/native/src/theme.rs`，语义与本章一一对应；业务代码只允许经 `rgb(TOKEN)` 取色。

### 2.1 表面与层级（Surfaces & Borders）

| 语义 Token | Hex 值 | 用途 | 
| ----- | ----- | ----- | 
| `--bg-canvas` | `#FFFFFF` | 主画布、对话阅读区、卡片默认底色 | 
| `--bg-sidebar` | `#F7F7F6` | 全局单侧栏背景（极轻暖灰） | 
| `--bg-drawer` | `#FAFAFA` | 右侧 `Diff / Verify / Shell` 审查抽屉底色 | 
| `--bg-subtle` | `#F2F1EE` | 胶囊切换底槽、Hover 轻反馈、次级徽章底色 | 
| `--bg-approval` | `#FDF8F0` | `NEEDS YOU` 暖奶油审批卡片底色 | 
| `--border-hairline` | `#E8E6E1` | 层间 `1px` 细线分隔、卡片默认边框 | 
| `--border-approval` | `#F2D9B1` | 审批卡片暖琥珀细边框 | 

### 2.2 文本与主操作（Typography & Actions）

| 语义 Token | Hex 值 | 用途 | 
| ----- | ----- | ----- | 
| `--text-primary` | `#1F1E1C` | 正文主文本、标题、高优先级操作文字 | 
| `--text-secondary` | `#6B6862` | 副标题、时间、仓库名、次级元信息 | 
| `--text-muted` | `#9C9890` | 无边框内联工具折叠行、占位符、禁用态 | 
| `--action-primary` | `#1F1E1C` | 主按钮填充（深炭黑，Hover `#33312E`，文字 `#FFFFFF`） | 

### 2.3 严格状态语义色（Status Semantics）

| 任务状态 | 主色 Hex | 浅底色 Hex | 使用场景 | 
| ----- | ----- | ----- | ----- | 
| `NEEDS_YOU` | `#D97706`（暖琥珀橙） | `#FDF8F0` | 侧栏待审批角标、看板置顶审批卡、状态点 | 
| `WORKING` | `#4F46E5`（柔和靛蓝） | `#EEF2FF` | 执行中状态点、轻量呼吸指示 | 
| `VERIFYING` | `#0891B2`（青色） | `#ECFEFF` | 运行验收门禁/单测中的状态指示 | 
| `READY_FOR_REVIEW` | `#059669`（柔和翠绿） | `#ECFDF5` | 验收通过待审查、测试通过标记 | 
| `FAILED / CONFLICT` | `#E11D48`（柔和玫红） | `#FFF1F2` | 任务报错、L3 红线硬拦截、合并冲突 | 
| `SLEEPING` | `#8C8881`（低饱和灰） | `#F2F1EE` | 已休眠 Worktree 与归档任务 | 

## 3. 排版与字号规范（含 CJK 适配）

* **正文字体栈**：`'Inter', 'Microsoft YaHei UI', -apple-system, BlinkMacSystemFont, sans-serif`

* **等宽代码字体栈**：`'JetBrains Mono', 'Cascadia Code', 'Consolas', monospace`

* **数字对齐**：全局端口、耗时、Token 数、百分比、Diff 行号必须启用 `font-variant-numeric: tabular-nums`。

* **字号与行高阶梯**：

  * 页面 / 任务主标题：`16px` / `font-semibold` / 行高 `1.4`

  * 对话正文与文档：`14px` / `font-normal` / 行高 `1.65`（兼顾中文阅读呼吸感）

  * 侧栏列表、徽章、表单标签：`13px` / `font-medium` / 行高 `1.4`

  * 内联工具折叠行、元信息时间戳：`12px` / `font-normal` / 行高 `1.4`

  * 代码块与 Diff 内容：`13px` / 等宽字体 / 行高 `1.55`

## 4. 空间布局、圆角与阴影

* **单侧栏骨架**：左侧仅保留**一条**可彻底收起的侧边栏（宽 `220px`，`Ctrl+B` 收起至 `0px`），严禁出现“48px 图标轨 + 220px 列表栏”的双重侧边栏。

* **最佳阅读宽度**：`Vela` 通用模式居中画布内容区限定 `max-width: 780px`（`760px–840px`），左右留足纯白呼吸空间。

* **顶栏高度**：统一 `44px`，Windows 11 Tauri 无边框窗口右上角 `— □ ×` 原生融入顶栏。

* **圆角尺度**：按钮/输入框小控件 `8px`；卡片与审批块 `12px`；悬浮输入框与双段胶囊 `14px` / `9999px`。

* **阴影克制**：层间优先用 `1px solid var(--border-hairline)` 分隔；仅悬浮输入框、下拉 Popover、Command 面板和底部批注胶囊允许极轻阴影（`0 4px 16px rgba(31, 30, 28, 0.06)`）。

## 5. 核心组件视觉与交互约定（`shadcn-vue`）

* **基础库原则**：全部基于 `shadcn-vue`（Reka UI + Tailwind CSS）本地源码定制；图标统一 `Lucide Icons`（`stroke-width: 1.5`）。

* **无边框内联工具折叠行**：对话流中的工具调用默认渲染为单行 `12px` `--text-muted` 文本（如 `▸ 用了 4 个工具`、`▸ 运行测试 · 3.8s · 通过`），**无背景色、无边框、无卡片阴影**；点击展开后以轻量浅灰左竖线缩进展示详情。

* **暖奶油审批卡片**：使用 `--bg-approval` 底色 + `--border-approval` 边框；主按钮用 `--action-primary`（深炭黑），次级操作用白底描边按钮，支持 `Enter` / `Esc` 快捷键提示徽标。

* **Diff 批注悬浮胶囊**：行级批注暂存后，在右侧 Diff 面板底部居中浮出深炭黑圆角胶囊（如 `2 条审查意见 · 发送给 Agent`），一键打包回传。

* **克制动效**：全站过渡时长严格控制在 `120ms–180ms`（`ease-out`）；仅 `WORKING` 状态点允许缓慢低幅呼吸；**明确禁用**弹簧过冲、玻璃拟态大面积模糊、霓虹发光与 Aceternity UI 风格炫技动效。

## 6. Do's & Don'ts（AI 写前端代码红线）

### Do（必须做到）

* 优先复用 `shadcn-vue` 已有原语并挂接本文件的语义 CSS 变量。

* 长对话流必用 `TanStack Virtual`，大文件 Diff（`> 2000` 行）默认折叠保护 60fps。

* 无待审批任务时直接隐藏总览看板顶部的 `NEEDS YOU` 区块，保持界面干净。

* 所有状态变更、报错、L3 红线拦截都用清晰平实的中文文案与语义色呈现。

### Don't（严禁出现）

* **严禁**把工具调用渲染成层层嵌套的带边框套娃卡片或原始终端滚屏。

* **严禁**引入紫色/蓝紫渐变、霓虹边框、玻璃拟态大阴影或营销页动效。

* **严禁**把侧边栏塞满密集按钮或恢复双重侧边栏结构。

* **严禁**在流式输出时强行把已向上翻阅历史的用户滚动条拉回底部。
