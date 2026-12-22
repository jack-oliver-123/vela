# DESIGN.md — Vela Design System

> **适用对象**：Vela 桌面界面研发与 AI Coding Agent（Tauri 2 + React + TypeScript + Tailwind CSS v4 + shadcn/ui + Motion + Windows 11）。
>
> **参考基准**：[Apple Human Interface Guidelines — 设计原则](https://www.google.com/search?q=https%3A%2F%2Fdeveloper.apple.com%2Fcn%2Fdesign%2Fhuman-interface-guidelines%2Fdesign-principles)（macOS）、WWDC18 *Designing Fluid Interfaces*、WWDC23 *Animate with Springs*、WWDC25 *macOS Tahoe* 光学与几何体系，并按 Windows 11 + WebView2 桌面生产力语境落地。
>
> **使用方式**：凡涉及页面、组件、样式、动效、文案或空态/报错态开发，必须遵循本文件的视觉气质、极少文字原则、设计令牌与三屏组件规范。代码令牌统一收敛于 [apps/web/src/index.css](https://www.google.com/search?q=apps%2Fweb%2Fsrc%2Findex.css) 的 Tailwind `@theme` CSS 变量。

---

## 1. 核心气质与极简克制准则

### 1.1 Vela 视觉气质

* **核心气质**：**温润纸面 × 极净留白 × Apple 物理工艺（Warm Paper-White × Craft）**。主画布保持纯暖纸白（`#FFFFFF`）与暖炭墨（`#1F1E1C`）的阅读呼吸感，单侧栏采用柔和浅暖灰（`#F7F7F6`）与 `1px` 细线（`#E8E6E1`）轻分界。
* **唯一高饱和区**：中性背景与文本严格收敛在暖纸白 / 暖炭黑光谱内，**仅任务状态语义点、Diff 增删色块、焦点光晕与 `NEEDS YOU` 暖奶油审批卡片允许出现彩色**。
* **品牌标识**：暖炭黑圆角方底 + 暖白三维折面丝带徽标（`docs/assets/vela-logo-512.png`），严禁帆船、渐变霓虹或立体发光图标。
* **平台基线**：Windows 11 桌面端（Tauri 2 + WebView2 + React），在 100% / 125% / 150% / 200% DPI 缩放下保持 `1px` 细线、内高光、中英文排版与等宽数字锐利。

### 1.2 极少文字与图标优先原则（Radical Copy Restraint）

* **能不写字就不写字**：只有「不写字就无法区分对象」的地方才放文字（如仓库名 `vela`、分支名 `main`、会话标题、命令原文、必要按钮动词）；其余一律交由纯图标 + Tooltip 或点击弹层承接。
* **隐藏默认环境与底层实现术语**：
  * Windows 桌面默认本地运行时**不在侧栏常驻显示 `Windows` / `Windows 本地`**；环境切换（Windows / WSL）收进设置，仅在主动切到 WSL 或连接断开异常时才露面提示。
  * **不在输入框明面写「隔离工作树」等底层机制词**；改用轻胶囊（`vela · main`）+ 点击弹层内的纯图标切换（`GitBranch` vs `Folder`）表达。
  * 侧栏底部不写「已归档」「设置」等文字，仅保留归档箱图标 + 数字角标（如 `4`）与设置齿轮图标。
  * 侧栏会话行不放「运行中 / 待审查」文字徽章，仅用 `6px` 语义色点 + 右对齐等宽相对时间（`16m`、`2h`）表达。
* **每屏只立一个主焦点**：
  * 首页保持 **75% 以上净留白**——不堆状态脉搏条、快捷卡片、副标题或侧栏常驻搜索框；打开只见 Logo、`今天推进什么？` 与一枚一体化大圆角输入框。
  * 按钮与确认卡直给动作与对象（如 `允许这一次`、`拒绝`、`交付改动`），严禁 PRD 腔、工程师腔或大段解释性文案。

### 1.3 交互铁律

* **复杂度留在底层与按需弹层**：高频主路径一步可达；仓库切换、Worktree / 分支选择、任务计划、多 Agent 任务图全部收进输入框底栏的 `+` 或轻胶囊弹层，不铺满首屏。
* **人始终掌舵**：流式输出绝不抢夺已向上翻阅的滚动条；高风险动作经暖奶油审批卡放行；随时支持打断、撤销与接管。
* **失焦降饱和**：窗口失去系统焦点时，侧栏选中胶囊、焦点环与强调态自动收敛褪色，恢复激活时平滑回亮。

---

## 2. 色彩与语义令牌（`apps/web/src/index.css`）

业务代码统一使用 Tailwind 主题语义类（`bg-card`、`bg-background`、`text-foreground`、`text-muted-foreground`、`text-faint`、`border-border`），禁止散写裸色号。

### 2.1 表面、线条与文本层级

| 语义角色 | Tailwind CSS 变量 | Light | Dark | 层级与用途 |
| :--- | :--- | :--- | :--- | :--- |
| 主画布（`CANVAS`） | `--color-card` | `#FFFFFF` | `#1A1918` | 首页与对话阅读主画布、Diff 纸面、输入框底面 |
| 单侧栏 / 窗体底面 | `--color-background` | `#F7F7F6` | `#22211F` | 左单侧栏与 44px 一体顶栏底面 |
| 轻底槽（`SUBTLE`） | `--color-muted` | `#F2F1EE` | `#2F2D2A` | 胶囊分段底槽、输入框内轻胶囊（`vela · main`）、用户气泡、Hover 抬升 |
| 选中 / 按压态 | `--color-active` | `#ECEAE6` | `#3A3733` | 侧栏内缩胶囊选中行、控件 pointer-down 压实底色 |
| 主文本 / 主按钮 | `--color-foreground` / `--color-primary` | `#1F1E1C` | `#F2F1EE` | 标题、正文、主按钮底色（文字取 `--color-primary-foreground`） |
| 次级文本 | `--color-muted-foreground` | `#6B6862` | `#C8C5BE` | 面包屑、次级元信息、图标默认态、未激活分段字 |
| 弱文本 | `--color-faint` | `#9C9890` | `#9E9A92` | 无边框内联工具折叠行、占位符（`输入任务…`）、时间戳、弱灰后缀（`Auto`） |
| 轻细线 | `--color-border` | `#E8E6E1` | `#3D3A36` | 侧栏分界、顶栏底线、静默边界 |
| 强细线 | `--color-border-strong` | `#D8D5CE` | `#524E48` | 输入框外轮廓、高对比描边、滚动条滑块 |
| 光学内高光 | `--specular` | `rgb(255 255 255 / 72%)` | `rgb(255 255 255 / 8%)` | 悬浮层与滑块顶部 `0.5px–1px` 内高光 |

### 2.2 严格状态与 Diff 语义色

| 语义状态 | CSS 变量 | Light 主色 | Dark 主色 | 配套浅底 / 边框 | 使用场景 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `NEEDS_YOU` | `--color-amber` | `#D97706` | `#F5B765` | `--color-amber-soft` (`#FDF8F0` / `#3D311E`) · `--color-amber-border` (`#F2D9B1` / `#7A5C2E`) | `Agents` 待审批数字角标、暖奶油审批卡、会话状态点 |
| `WORKING` | `--color-info` | `#4F46E5` | `#ABA5FF` | `--color-info-soft` (`#EEF2FF` / `#25234A`) | 运行中会话 `6px` 呼吸状态点 |
| `VERIFYING` | `--color-cyan` | `#0891B2` | `#71D6E4` | `#ECFEFF` / `#1B353B` | 运行门禁与测试中的状态点 |
| `READY_FOR_REVIEW` | `--color-success` | `#047857` | `#72D6AB` | `--color-success-soft` (`#ECFDF5` / `#183328`) | `Verify` 通过绿点、门禁勾选标记 |
| `FAILED / CONFLICT` | `--color-danger` | `#BE123C` | `#FF98A9` | `--color-danger-soft` (`#FFF1F2` / `#3B2227`) · `--color-danger-border` (`#FECDD3` / `#6B373E`) | 任务报错、红线拦截、合并冲突 |
| `SLEEPING` | `--color-sleeping` | `#8C8881` | `#9A968E` | `--color-muted` | 已休眠或归档任务 |

* **Diff 行级语义底色**：新增行 `#F0FDF4`（Dark `#183328`）、删除行 `#FFF1F2`（Dark `#3B2227`，删字 `#9F1239` / `#FF98A9`）、选中/批注行 `#FFF4DD`（Dark `#3D311E`）、Hunk 区块头 `#F5F4F0`（Dark `#272523`）。

---

## 3. 排版、几何与动效规范

### 3.1 光学字号阶梯（含 CJK 适配）

* **正文字体栈**：`"Inter Variable", "Microsoft YaHei UI", "Segoe UI Variable", system-ui, sans-serif`
* **等宽代码字体栈**：`"Cascadia Code", "JetBrains Mono", Consolas, monospace`
* **等宽数字（`tabular-nums`）**：时间（`16m`）、Diff 统计（`+28 -6`）、行号、耗时（`3.8s`）、归档角标（`4`）统一开启等宽数字，杜绝横向抖动。

| 层级 | 字号 | 字重 | 行高 | 字距 | 典型用途 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `Hero` | `28px` | `600` | `1.18` | `-0.02em` | 首页居中标题 `今天推进什么？` |
| `Title` | `15px–16px` | `600` | `1.35` | `-0.01em` | 审批卡片标题、弹窗主标题 |
| `Body` | `14px` | `400` | `1.65` | `0` | 对话正文、输入框文字（保留中文呼吸感） |
| `Label` | `13px` | `500 / 400` | `1.4`（代码 `1.55`） | `0` | 侧栏会话行、分段标签、按钮、Diff 代码 |
| `Meta` | `12px` | `400` | `1.4` | `0` | 无边框内联工具折叠行、顶栏面包屑、命令元信息 |
| `Micro` | `11px` | `500` | `1.3` | `+0.01em` | 快捷键键帽（`Esc`、`↵`）、时间戳、角标数字 |

### 3.2 空间骨架与同心圆角

* **单侧栏骨架**：左侧仅保留**一条**可收起单侧栏（宽 `228px`，`Ctrl+B` 收起至 `0px`）；严禁「图标轨 + 列表栏」双侧栏。
* **统一 44px 无边框顶栏**：原生 Windows 11 窗口控制键（`—` `□` `×`）融入顶栏右侧，中间承载页面标题或面包屑（`Vela` / `order-service / feat/refund`）。
* **阅读宽度与 Focus 双栏**：首页与对话页主内容区居中限定 `max-width: 720px`（`700px–760px`）；开启右侧 Diff 审查时进入 **Focus 双栏模式**（默认自动收起侧栏，左 40% 对话 / 右 60% Diff 与验证）。
* **同心圆角标尺**（嵌套容器遵循 `R_inner = max(R_outer - padding, 0)`）：
  * `--radius-xs`: `6px`（键帽、微标签）
  * `--radius-sm`: `8px`（侧栏选中胶囊、弹出菜单行、按钮）
  * `--radius-md`: `12px`（审批卡片、工作树弹层、常规卡片）
  * `--radius-xl`: `16px`（模态框、命令面板）
  * `--radius-composer`: **`24px–26px`**（首页与对话页一体化大圆角输入框）
  * `--radius-pill`: **`9999px`**（`Vela | Agents` 全圆角胶囊切换、`Diff | Verify` 切换、输入框轻胶囊 `vela · main`、发送按钮、悬浮审查意见胶囊）

### 3.3 光学阴影与物理弹簧动效（Motion）

* **三档阴影**：`--shadow-segment`（分段滑块微抬升）、`--shadow-panel`（一体化输入框、Worktree 弹层、悬浮审查意见胶囊——**不叠加暗色遮罩**）、`--shadow-modal`（模态框与 `⌘K` 快速切换，配合遮罩聚焦）。
* **弹簧预设**：
  * **`smooth`**（`duration: 0.30–0.40s, bounce: 0`）：侧栏收展、Focus 分屏滑出、工具折叠展开、弹层进出。
  * **`snappy`**（`duration: 0.22–0.30s, bounce: 0.12`）：全圆角分段滑块切换、悬浮审查胶囊弹出、箭头旋转 `90°`。
  * **`press`**（pointer-down 即刻响应）：`scale(0.97)` + `--color-active` 压实底色。
  * **`breathe`**（`1800ms` 低幅周期）：**仅限** `WORKING` 的 `6px` 状态点，其余状态一律静止。
* **减弱动态降级**：系统启用 `prefers-reduced-motion: reduce` 时，位移与弹性缩放统一降级为 `150ms` 交叉淡化。

---

## 4. 三屏架构与模块化组件拆解规范

全产品以 **首页 → 对话页 → 分屏 Diff / 验证页** 三屏构成核心闭环，组件统一归口于 `apps/web/src/components/`，最大化复用外壳与输入框。

### 4.1 公共外壳与首页（6 个核心组件）

| 组件 | 路径 | 职责与视觉/文字边界 |
| :--- | :--- | :--- |
| `WindowTitlebar` | `layout/WindowTitlebar.tsx` | 44px 一体顶栏。左：纯图标 `收起侧栏`、`搜索 ⌘K`、`新建会话`；中：`Vela`（进会话后切 `repo / branch` 面包屑）；右：对话态显纯图标 `分屏 Diff` 开关 + 原生 Win11 窗口控制键 |
| `ModeSegmented` | `sidebar/ModeSegmented.tsx` | 侧栏顶部全圆角胶囊切换（`rounded-full`，`#F0EFEA` 槽 + `1px` 细边 + `3px` 内边距）。激活态白色全圆角滑块配 16px 单色 Vela 丝带小图标 + `Vela`；右侧配浅灰星芒图标 + `Agents` + 待审批琥珀数字角标（无待审批时隐藏角标）。**不显示默认 `Windows` 标签** |
| `SessionItem` | `sidebar/SessionItem.tsx` | 按仓库折叠分组。单行结构：会话标题 + 右对齐等宽相对时间（`16m`）+ 必要时的 `6px` 状态点（运行中靛蓝 / 待审批琥珀）。选中态采用左右内缩 `8px` 的 `--color-active` 圆角胶囊；Hover 时按需显星标 |
| `SidebarFooter` | `sidebar/SidebarFooter.tsx` | 极简纯图标底栏。左：归档箱图标 + 数字角标（如 `4`）；右：设置齿轮图标（环境切换、引擎、MCP、策略均收于设置弹层） |
| `HomeComposer` | `home/HomeComposer.tsx` | 首页核心大圆角一体化输入框（`24px–26px` 圆角、**无内部横分割线**、占位仅 `输入任务…`）。左底栏：裸 `+`（弹出任务计划 / 多 Agent 任务图 / 添加仓库）+ 单颗无边框浅灰胶囊（`vela · main`）；右底栏：无边框裸排 `vela-builtin`（主墨色）+ `Auto`（弱灰次级字）+ 暖炭黑圆形 `↑` 发送键 |
| `WorktreePopover` | `home/WorktreePopover.tsx` | 锚定于 `vela · main` 胶囊的轻浮层（`12px` 圆角、`--shadow-panel`）。顶部为纯图标分段 `[GitBranch \| Folder]` 切换隔离工作树与项目目录（零解释文案），下方直列仓库与分支选项（选中行右侧 `✓`） |

### 4.2 对话页（4 个核心组件，复用公共外壳）

| 组件 | 路径 | 职责与视觉/文字边界 |
| :--- | :--- | :--- |
| `MessageStream` | `chat/MessageStream.tsx` | 居中 `720px` 阅读列。用户消息采用右对齐无边框浅暖灰胶囊（`--color-muted`，`18px` 圆角）；AI 正文左对齐直接落纸面，不套气泡框，保持 `1.65` 行高 |
| `ToolFoldRow` | `chat/ToolFoldRow.tsx` | **无边框内联工具折叠行**。默认折叠为单行 `12px` 弱灰字（`▸ 读取了 3 个文件 · 0.4s`），无背景、无边框、无阴影；点击展开后 `▸` 顺滑旋转 `90°`，以一条 `1px` 浅灰左竖线承接静默等宽详情与改动统计（`+28 -6`） |
| `ApprovalCard` | `chat/ApprovalCard.tsx` | 暖奶油策略门禁卡（`--color-amber-soft` 底 + `--color-amber-border` 边、`12px` 圆角、`6px` 琥珀点）。仅展示动作标题（`允许运行本地测试？`）、等宽命令行条、命中规则名（`shell.exec`）与右对齐操作钮：`拒绝 Esc`（白底描边）与 `允许这一次 ↵`（深炭黑主钮） |
| `ChatComposer` | `chat/ChatComposer.tsx` | 复用 `HomeComposer` 的 `26px` 大圆角一体化无边框样式，占位切为 `继续对话…`；AI 流式输出中，右侧圆形 `↑` 原位切为深炭黑圆形内嵌 `■` 停止键 |

### 4.3 分屏 Diff 审查与验证页（4 个核心组件，Focus 双栏）

点击顶栏右上角分屏图标后，左侧栏默认自动收起，主区域平滑过渡为 **左 40% 对话 / 右 60% 审查** 双栏（`1px --color-border` 竖线分割）：

| 组件 | 路径 | 职责与视觉/文字边界 |
| :--- | :--- | :--- |
| `ReviewHeader` | `review/ReviewHeader.tsx` | 44px 右栏顶条。左：全圆角胶囊切换 `Diff \| Verify`（验证全部通过时 `Verify` 右侧亮 1 颗 `6px` 绿点，不写文字徽章）；右：裸排文件名下拉（`refund_state.rs ▾`）与等宽 `+28 -6`，省去常驻文件树 |
| `DiffCodeBlock` | `review/DiffCodeBlock.tsx` | 纯纸白等宽统一 Diff 视图，双列等宽行号；增删与批注行使用三组浅语义底色（`#F0FDF4` / `#FFF1F2` / `#FFF4DD`），大文件（`> 2000` 行）默认折叠保护 60fps；行级批注单行轻嵌（如 `L47 · 锁超时后需显式释放连接`） |
| `ReviewFloatPill` | `review/ReviewFloatPill.tsx` | 存在暂存批注时，在右栏底缘居中以 `snappy` 弹簧浮出深炭黑全圆角胶囊（`#1F1E1C`、`--shadow-panel`、`2 条意见 · 发送给 Agent ↵` + 弱灰清空 `×`），**不叠加遮罩**，一键打包回传对话 |
| `VerifyEvidence` | `review/VerifyEvidence.tsx` | 切至 `Verify` 时呈现极简门禁清单：每项校验仅一行（`✓ cargo test -p order-service · 3.8s`、`✓ cargo clippy · 0 warnings`），点击单行按需展开原始日志；右下角收敛为一颗主按钮 `交付改动` |

---

## 5. Do's & Don'ts（AI 编写界面代码红线）

### Do（必须做到）

* 全部颜色、圆角、阴影与动效令牌统一从 `apps/web/src/index.css` 取用，优先复用 `apps/web/src/components/ui` 既有基础件；图标统一使用 `lucide-react`（`stroke-width: 1.5`）。
* 所有可点击控件必须同时具备 Hover 轻抬升与 pointer-down 即刻反馈（`active` 压实），键盘导航呈现贴合控件圆角的连续焦点环（Focus Halo）。
* 保持**极少文字**：新加任何一行提示文字、徽章或按钮标签前先自检「删掉或换成图标会不会导致误操作」，不会则删。
* 严格保持首屏 >= 75% 净留白，长对话流使用虚拟列表或分页投影，无待审批动作时直接隐藏审批卡与 `Agents` 数字角标。
* 界面改动必须通过 `pnpm --dir apps/web typecheck`、`pnpm --dir apps/web test` 与 `pnpm --dir apps/web build` 验证。

### Don't（严禁出现）

* **严禁**在首页堆砌额外快捷卡片、状态脉搏条、副标题、营销 Slogan 或常驻搜索框。
* **严禁**在默认 Windows 环境下常驻显示 `Windows` / `Windows 本地` 标签，或在输入框明面写「隔离工作树」等底层术语。
* **严禁**在输入框内部加横分割线，或在底栏堆砌带重边框的原生 `<select>` 表单下拉框。
* **严禁**把工具调用渲染成带边框、带阴影的嵌套卡片或原始终端滚屏。
* **严禁**使用紫色/蓝紫渐变、霓虹发光、高弹跳（`bounce > 0.2`）卡通动画或双重侧边栏结构。
* **严禁**在流式输出期间强行将用户已向上翻阅历史的滚动条拉回底部。