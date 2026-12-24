# AGENTS.md — Vela Engineering Contract

> **角色**：Vela 仓库的机器可读工程宪法。根文件严格控制在 150 行内，遵循最小 Token 预算原则。  
> **治理红线**：Coding Agent **严禁擅自删改或弱化本文件中的任何硬性约束**；如需新增或调整规则，只能提出建议由人类审阅合入。

## 1. 项目定位与技术栈锁定

- **产品**：Vela — 面向个人全栈开发者的 Local-first ADE（Windows 11 桌面端）。
- **核心架构**：`apps/desktop`（Tauri 2 桌面壳）+ `apps/web`（React + TypeScript 界面）+ `crates/vela-core`（进程内核心与归一化事件）+ `crates/vela-native`（Windows Job Object / 凭据 / 终端 helper）+ 外部 ACP Agents。
- **锁定技术栈**：Rust Cargo workspace、Tauri 2、React + TypeScript + Tailwind CSS + shadcn/ui + Motion、SQLite（WAL）、Windows Job Object、ACP/MCP。Node/pnpm 仅用于构建前端，不是桌面运行依赖。
- **V0.1 明确不做**：移动端/远程 Relay、自研代码编辑器、自研多语言 LSP 引擎（统一借力 Serena MCP）、向量数据库个人记忆（坚持 Markdown-first）。

## 2. 常用命令（以仓库 `Cargo.toml` 为准）

- 格式检查：`cargo +nightly fmt --all -- --check`
- 静态检查：`cargo +nightly clippy --locked --workspace --all-targets -- -D warnings`
- 前端检查：`pnpm --dir apps/web typecheck && pnpm --dir apps/web test && pnpm --dir apps/web build`
- 单元测试：`cargo +nightly build --release --locked -p vela-native && cargo +nightly test --release --locked -p vela-desktop -p vela-core -p vela-native -- --test-threads=1`
- 桌面构建：`pnpm --dir apps/web build && cargo +nightly build --release --locked -p vela-desktop -p vela-native`
- 便携包：`cargo +nightly run --locked -p xtask -- build-portable`
- 文档断链：`cargo run --locked -p xtask -- check-docs-links`
- OpenSpec 校验：`cargo run --locked -p xtask -- check-openspec`（存量违规记账于 `openspec/known-violations.txt`，基线只许缩小）
- 环境体检：`.\target\release\vela-native.exe doctor`

## 3. 不可逾越的工程红线

1. **Windows 专项底线**：
   - 所有子进程与 JSON-RPC stdio 强制 UTF-8，严禁依赖系统默认 GBK。
   - 受管 Worktree 必须落盘在短路径 `%USERPROFILE%\.vela\wt\<short-id>`，并绑定进程树回收（Windows Job Object）防 `EBUSY`。
   - `sharedDirectories` 优先用 Directory Junction；**严禁**将编译产物目录（如 `target/`、`build/`）设为共享。
2. **协议与状态真相源**：
   - 界面与核心状态机只能消费 `crates/vela-core` 归一化后的内部事件流（`events.seq`），**严禁**在界面直接耦合 ACP v1/v2 原始报文。
   - Diff 与 Checkpoint 严格以真实 Git Worktree 为真相源，不强依赖 ACP Client 侧文件回调。
3. **安全与审批铁律**：
   - `operator_policies`（全局 L3 `Deny`）与 `session_grants`（会话临时放行）必须物理分表；审批响应绝不可修改全局策略。
   - Policy Evaluator 返回 `Ask` 或 `Deny` 时必须显式透传命中规则名与原因，**严禁静默拦截导致会话假死**。
   - 未经用户信任的外部仓库，默认冻结 `.vela.yaml` / `.vela/hooks/` 可执行命令与第三方 `SKILL.md`。
4. **自研内核缓存铁律**：
   - `System Prompt → 固定排序工具 Schema → 仓库 AGENTS.md` 必须保持 Append-Only 稳定前缀；动态时间与任务状态一律追加在最新 `user` 消息尾部。
5. **UI、交互与产品规范（详见 `DESIGN.md`）**：
   - **正向设计原则（Apple HIG）**：以**宗旨、自主权、责任、熟悉度、灵活性、简约、精雕细琢、愉悦**为权衡准绳——不挡路、可回退、透明护安全、兼顾多输入与上下文、只留必要内容、不把愉悦等同于装饰。
   - **视觉**：单侧栏可收起、无边框内联工具折叠、使用 `apps/web` 的 shadcn/ui 风格组件与主题令牌；用留白、对齐与清晰视觉层级承载信息密度，颜色/阴影/渐变必须有功能理由；**严禁**炫技动效、紫色霓虹渐变、双重侧边栏、过度卡片化/容器套容器、塞满页面、无意义装饰小字或功能界面 Slogan。
   - **交互**：复杂度留在底层、界面保持简单，高频路径直达、二级功能按需展开；操作后立即反馈，动画进出保持空间连续性且可打断；日常保持克制，关键时刻可有仪式感。
   - **文案**：说人话、一句话只表达一个意思，直给结果、后台处理尽量无感；能删 30% 就继续删，**严禁**无意义解释性文案、PRD/工程师/咨询报告腔，不向用户解释内部架构与技术实现。
   - **哲学**：功能可用只是基本要求，全产品遵循统一设计语言；Demo 尽可能使用真实交互，Onboarding 等一次性关键体验同样反复打磨；AI 负责实现，产品判断和审美决策由人主导。
6. **复用优先（禁止重复造轮子）**：
   - 新增任何能力前，**必须先在 GitHub 检索现成实现**（含上游项目、fork、现有依赖与同类竞品）；有成熟可用方案就集成，确实没有才自研。
   - 引用外部项目前必须核验：许可证、最近提交与维护活跃度、Windows x64 支持、能否固定到具体提交 SHA，以及是否破坏本节其它红线。
   - 自研决定必须写入 OpenSpec 的 `design.md`：列出检索关键词、候选项目与不采用的具体原因。**禁止只写结论不写依据**。
   - 不得以「可控性」「自己写更快」为由跳过检索；也不得为复用而引入破坏红线的依赖（如需要 Node 运行时、Electron 或常驻外进程）。Tauri 2 使用 Windows 系统 WebView2 作为界面运行时，不视为违反本红线。

## 4. 按需查阅文档（Progressive Disclosure）

- 能力基线与验收场景（需求唯一真相源）：`openspec/specs/`；进行中的变更：`openspec/changes/`
- 分版本演进路线、缺口排期与规划真相源：`ROADMAP.md` + `docs/roadmap/`
- Cargo 工作区边界与依赖拓扑：`docs/ARCHITECTURE.md`
- 产品与设计规范、视觉 Token 与禁忌：`DESIGN.md`（凡改界面、交互或文案必读）
- 活跃避坑清单：`LESSONS.md`（每次开工前必速览）
- 仓库工作区与验收配置：`.vela.yaml`

## 5. 工作流与交付纪律

1. **先读错题再动工**：开启非琐碎任务前先扫一遍 `LESSONS.md`；涉及 3 步以上或多文件改动先给简明计划再写代码。
2. **最小改动半径**：优先修改已有文件与复用现有抽象，不顺手重构无关代码。
3. **验证先于“完成”**：未运行对应 `check` / `test` / `build` 前，禁止宣称完成；状态汇报仅用客观二值结果（“已通过”或“未通过 + 报错”），禁止“大约 95% 完成”类模糊表述。
4. **错误必须响亮**：禁止吞掉异常返回空值掩盖故障；无法验证时直说未验证并给出验证步骤。
5. **自我改进闭环（Self-Improvement Loop）**：只要被用户指出错误或返工，**在继续任务前**先按规则更新 `LESSONS.md`（存在同类则累加 `[xN]`，达到 `[x3]` 时提醒用户晋升为 Lint/单测或本文件规则）。

## Agent skills

本项目采用 Matt Pocock 的 engineering skills 作为工程技能：grill、tdd、code-review、to-spec、to-tickets、triage 等流程按 `docs/agents/` 的配置执行。OpenSpec 作为规格依据（需求真相源）：`openspec/specs/` 与 `openspec/changes/`，每个版本一个 change，含 proposal/specs/design/tasks 四件套，design.md 须含复用调研。

### Issue tracker

Issues live in GitHub Issues for jack-oliver-123/vela. See `docs/agents/issue-tracker.md`.

### Triage labels

Default five-role vocabulary (needs-triage, needs-info, ready-for-agent, ready-for-human, wontfix). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context layout: root `GLOSSARY.md` plus `docs/adr/`. See `docs/agents/domain.md`.
