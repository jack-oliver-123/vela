# Vela V0.1 需求规格说明书（PRD + NFR + UI/UX + 契约规范）

**文档状态**：V0.1 跨阶段完整规格；版本范围与验收以路线图为唯一事实源。

**目标平台**：Windows 端优先（Web 浏览器 + Windows 11 Tauri 2 桌面端）

**核心技术方向**：TypeScript 全栈 Monorepo（`pnpm` + Vue 3 + `shadcn-vue` + Tailwind CSS + Fastify + SQLite + `@agentclientprotocol/sdk` + Tauri 2）

## 版本范围与需求分级

* 本文覆盖跨阶段需求，不表示所有条目都在同一版本交付。P0 / P1 / P2 沿用原需求优先级；**P0 不等于 `v0.1.1001` 必做**。每个 FR 末尾的「目标版本」才是交付归属，唯一依据为 [ROADMAP.md](../../../../ROADMAP.md) 与 [docs/roadmap/v0.1.1001.md](../../../roadmap/v0.1.1001.md)–[v0.1.1006.md](../../../roadmap/v0.1.1006.md)。本轮确认中尚未写入路线图的条目，待路线图同步提交。

* `v0.1.1001` 只交付 Windows Web MVP：本地 daemon、单仓隔离 Worktree、一个外部 ACP Agent、事件流与续传、审批拦截、Diff、本地提交、仓库信任与本地鉴权（REST/WS Token、Origin 校验）。

* 未在 `v0.1.1001` 交付的 P0 需求按路线图归属到 `v0.1.1002`–`v0.1.1006`：完整 Web 闭环、多仓、批注与 Checkpoint 为 `v0.1.1002`；桌面壳与 Rust Job Object 为 `v0.1.1003`；自研内核、双引擎、多任务并发、Mission Control、Steer & Queue 与可交互 Shell 为 `v0.1.1004`；WSL、质量闭环、Artifacts 画布、Push/PR/MR、记忆库与成本账本为 `v0.1.1005`；高阶智能协调与统一规范/技能库为 `v0.1.1006`。

## 1. 产品定位与范围边界

### 1.1 一句话定位

**Vela** 是一个面向全栈个人开发者的 **Local-first 智能体开发环境（ADE）**。它采用“双引擎 + 双模式”设计：既是自带自研 Agent 内核的温润个人 AI 工作台，也是原生基于 **ACP（Agent Client Protocol）** 的多 Worktree 并行编码编排与代码审查台。

### 1.2 工程命名与本地约定

| 约定项 | 规范值 | 说明 | 
| ----- | ----- | ----- | 
| 产品 / 仓库名 | `vela` | 统一产品标识与 Monorepo 根目录名 | 
| CLI 与守护进程 | `vela` / `velad` | `velad` 为无头本地控制面守护进程，前端 Web 与桌面端同源连接 | 
| 仓库级配置文件 | `.vela.yaml` / `.vela.local.yaml` | 声明 Worktree 共享依赖、拷贝配置、端口/DB 隔离与分级验收命令 | 
| 本地数据目录 | `%USERPROFILE%\.vela\` | 存放 `vela.db`、日志、Markdown 记忆库与短路径 Worktree（`wt\<short-id>`） | 

### 1.3 双引擎统一架构

为避免同时维护两套 UI 渲染与审批协议，Vela 采用 **“执行引擎双轨，通信协议全走 ACP”** 的原则：

* **自研 Vela Agent（第一方内置 ACP 引擎）**：同进程内实现标准 ACP 接口，负责多厂商大模型直连、热切模型、推理强度调节、Memory/Skills/Artifacts 原生融合，同时服务 `Vela` 通用模式与 `Agents` 编码模式。

* **外部 ACP Coding Agents（第三方引擎）**：以子进程方式接入本地已安装的 ACP 兼容工具（如 Claude Agent、Gemini CLI、Codex、OpenCode、Kiro 等），直接复用用户已有订阅。

### 1.4 V0.1 明确不做（Out of Scope）

* **不做移动端与远程中继**：V0.1 仅做 Windows 桌面端与本机浏览器，`velad` 仅监听 `127.0.0.1`，不开发手机端布局、原生 iOS/Android App、二维码配对及外网加密 Relay。

* **不自研代码编辑器与多语言 LSP 引擎**：重度手写编辑通过“Open in IDE”一键调起本机 IntelliJ IDEA / VS Code；符号级代码理解通过统一 MCP Client 接入 Serena MCP（或桥接本机 JetBrains 索引），避免重造 IDE 轮子。

* **不引入重型向量数据库做个人记忆**：长期记忆坚持 Markdown-first，后续按需叠加本地 SQLite FTS5，避免黑盒 Embedding 排障与额外服务负担。

* **不做云端多租户与团队权限**：聚焦单人全栈开发效率与本地隐私安全。

## 2. 竞品调研核心洞察与差异化

在设计 Vela 之前，调研了 2026 年主流 ADE 与协议生态，吸收各家所长并规避其短板：

| 参考产品 / 标准 | 核心借鉴点 | Vela 的演进与取舍 | 
| ----- | ----- | ----- | 
| [Alma](https://alma.now/) + [Herdr](https://github.com/herdrdev/herdr-core) | 自研通用 Harness 与外部 Coding Agent 运行时分离；纸感极简对话流、无边框内联工具折叠、单侧栏双段切换 | 保留 Alma 极简骨架与无框内联折叠风格，将底层运行时收拢为原生 ACP + 自研内核双轨。现状：上游 [herdrdev/herdr-core](https://github.com/herdrdev/herdr-core) 为 Apache-2.0，已有 [jack-oliver-123/herdr-core](https://github.com/jack-oliver-123/herdr-core) fork；Vela 在 `v0.1.1002` 只做可选的只读观察适配，不引入运行时依赖，不接管审批与任务状态。 |
| [Orca](https://zenn.dev/suwash/articles/orca_20261003?locale=en) | 每任务独立 Git Worktree、`sharedDirectories` 与 `.worktreeinclude` 双轨文件处理、行级 Diff 批注回传、Design Mode | 吸收 Worktree 双轨隔离与批注回传，用 Tauri 2 替代 Electron 降内存；Design Mode 后置至 P2，避免 V0.1 过重 | 
| [OpenAI Codex](https://zenn.dev/suwash/articles/codex-app-server_20260514) | `Local / Worktree` 双执行模式、四档沙箱（`readOnly` / `workspaceWrite` 等）、三值 Policy Evaluator、`/status` + `/compact` + 会话级记忆开关、`doctor` 体检与 Automations | 吸收双执行模式、只读先行、`vela doctor` 与显式上下文操控，并规避 Codex 在 Windows 下策略静默拦截不弹窗的死锁坑 | 
| [T3 Code](https://github.com/pingdotgg/t3code) | 线程级 Checkpoint 回滚、运行中排队追问、只读 AI 预审导读、将“掉帧当 Bug 修”的性能意识 | 纳入 P0/P1 核心清单，作为解决“审查瓶颈”和“Agent 跑偏”的标准动作 | 
| [AWS Kiro](https://kiro.dev/docs/specs/) | `requirements.md`（EARS）→ `design.md` → `tasks.md` 三段式 Spec、Quick Spec 与 [事件 Hooks](https://www.gaipack.ai/blog/spec-driven-development-kiro)（如 `PostTaskExec`） | **轻重分流**：日常小改动直聊不设门禁；事件 Hooks 与可选 Spec 纳入 P1，多 Worktree DAG 并行派发纳入 P2 | 
| [Google Antigravity](https://antigravity.google/docs/learn/verification-and-guardrails/) | [证据型产物（Evidence Artifacts）](https://marketplace.visualstudio.com/items?itemName=Google.google-antigravity)（UI 截图/录屏 + 控制台巡检报告）与独立 `@verifier` 审查 | **先做展示再做内嵌**：P1 在 `Verify` 面板直接挂载 Playwright 巡检截图与报错摘要，低成本补齐前端可视化验收 | 
| [Serena MCP](https://github.com/oraios/serena) / [Kiro LSP](https://kiro.dev/docs/tools/code-intelligence/) | 通过 LSP 或 JetBrains 插件提供符号级检索、引用查找与重构，大幅降低大仓库 `grep` 的 Token 浪费 | **借力不自研**：P0 通过统一 MCP Client 预置 Serena MCP 模板一键启用，Java/TS 仓库直接复用成熟语义索引 | 
| [Anthropic 上下文工程](https://platform.claude.com/cookbook/tool-use-context-engineering-context-engineering-tools) + [Manus KV-Cache](https://mnemoverse.com/docs/research/agents/kv-cache-context-engineering) | 工具输出源头限流 + 批量 Tool-Result Clearing + 稳定前缀 Append-Only 缓存 + [Markdown-first 文件记忆](https://cenrax.substack.com/p/understanding-openclaw-architecture) | 纳入自研 Vela Agent 核心规格，直接解决长会话 Context Rot 与 100:1 输入输出比下的 Token 成本失控 | 
| [OpenChamber](https://openchamber.dev/blog/agentic-development-environment/) | 66,320 条社区反馈揭示三大真痛点：Token 账单失控、审查成为瓶颈、无人值守卡死与安全风险 | 设立预算熔断、验收自愈门禁、四级权限审批矩阵与 WIP 软限流 | 
| [ACP 协议](https://agentclientprotocol.com/protocol/v1/overview) / [v2 迁移](https://agentclientprotocol.com/protocol/v2/migration) | 标准化编辑器与 Agent 通信；v2 移除 Client 侧 `fs/terminal` 执行能力，强化 `elicitation` 结构化提问 | Diff 与 Checkpoint 严格以真实 Git Worktree 为真相源，不强依赖 v1 Client 文件回调 | 

## 3. 功能需求规格（Functional Requirements）

优先级定义：**P0**（产品最小闭环必做，可跨版本交付）、**P1**（后续核心体验）、**P2**（远期进阶）。P0 不绑定 `v0.1.1001`；各条 FR 的「目标版本」为唯一交付归属。

### FR-1 仓库与全栈工作区隔离

* **FR-1.1 多仓库注册（P0）**：支持注册多个本地 Git 仓库，配置默认基线分支（如 `origin/main`），并标记执行环境（`Windows 本地` 或 `WSL 发行版`）。**目标版本：`v0.1.1001`（单仓注册与基线）；`v0.1.1002`（多仓注册）；`v0.1.1005`（WSL 执行环境）。**

* **FR-1.2 `Worktree` 与 `Local` 双执行模式（P0）**：新建任务默认走 **`Worktree`**（后台异步 `git fetch` + `git worktree add` 实现并行隔离），同时保留 **`Local`** 轻量模式（直接在当前工作目录修改，适合单线程快速小修与现场排查）；支持发现并纳管外部手动创建的 Worktree。**目标版本：`v0.1.1001`（单仓隔离 Worktree）；`v0.1.1002`（`Worktree / Local` 双模式与外部 Worktree 纳管）。**

* **FR-1.3 `.vela.yaml` 双轨文件初始化（P0）**：

  * `sharedDirectories`：大体积可再生依赖（如 `node_modules`）在 Windows 下默认优先创建 **Directory Junction**（无需管理员权限），WSL 下建 symlink，失败时优雅降级为拷贝；严禁共享编译产物目录（如 Maven `target/` 或 Gradle `build/`）。

  * `copyFiles`：每任务独立的敏感与本地配置文件（如 `.env.local`、`application-local.yml`）按白名单独立拷贝。

  **目标版本：`v0.1.1002`（`.vela.yaml` / `.vela.local.yaml` 合并、Junction 与 `copyFiles` 白名单）；配置信任冻结见 FR-7.3。**

* **FR-1.4 全栈端口与数据库隔离（P0）**：按任务槽位自动分配不冲突的前后端端口段（如 `BACKEND_PORT`、`FRONTEND_PORT`）并做 TCP 占用探测顺延，注入任务环境变量；支持注入独立数据库 Schema/前缀变量（如 `DB_SCHEMA`），防止并行集成测试互相清表污染。**目标版本：`v0.1.1002`。**

* **FR-1.5 进程树强回收与安全清理（P0）**：每个 Worktree 启动的所有子进程绑定至独立进程树（Windows Job Object 机制），停止任务或清理 Worktree 时终止整棵进程树释放端口与文件句柄（避免 `EBUSY`）；删除前检查未提交改动与未合并分支，Daemon 启动时自动对账清理孤儿 Worktree。**目标版本：`v0.1.1001`（停止与安全清理边界）；`v0.1.1002`（孤儿 Worktree 对账）；`v0.1.1003`（Windows Job Object 进程树回收与原生压测）。**

### FR-2 自研 Vela Agent 内核（Built-in Harness）

* **FR-2.1 多厂商模型路由与热切换（P0）**：统一接入 OpenAI、Anthropic、Gemini、DeepSeek、OpenRouter、本地 Ollama 及任意 OpenAI-compatible 端点；支持按角色分派模型（如规划/编码用强模型，摘要/Commit 用轻量模型）、推理强度调节（`Low / Medium / High`）与同会话中途切换模型。**目标版本：`v0.1.1004`。**

* **FR-2.2 三层上下文治理与显式操控（P0）**：实现标准规划 → 工具调用 → 观察 → 自纠循环，内置最大步数与重复报错熔断，并执行三层渐进式上下文治理：

  * **Tool-Result 源头限流与批量清理**：所有读文件/搜索/Shell 工具强制分页或上限截断（显式告知截断范围与重查方式，严禁静默截断）；达到水位线时批量将历史过期 `tool_result` 替换为短占位符并保留 `tool_use` 轨迹，避免逐轮改动打穿缓存前缀。

  * **高保真 Compaction**：窗口逼近上限或用户手动触发 **`/compact`** 时，保留最近几轮原文，将更早历史压缩为结构化接力摘要（强制保留架构决策、已修改文件、未解决报错与待办项）。

  * **透明状态观测（`/status`）**：实时展示 `cached_input`、`fresh_input`、**KV-Cache 命中率**、已加载的 `AGENTS.md` / Skills / MCP 清单。

  **目标版本：`v0.1.1004`。**

* **FR-2.3 原生全栈工具集与快捷输入（P0）**：内置文件切片读取、精准局部 Patch 编辑、`glob`/`grep` 检索、受权限管控的 Shell 执行、Web 搜索/抓取；输入框原生支持 `@` 引用文件/目录与 `/` 触发快捷命令与技能。**目标版本：`v0.1.1002`（`@` 文件引用与 `/` 本地命令）；`v0.1.1004`（自研内核原生工具集）。**

* **FR-2.4 统一 MCP Client 与语义索引预置模板（P0）**：内置标准 MCP Client；用户在 Vela 中配置一次 MCP Server 后，自研 Vela Agent 直接加载，外部 ACP Agent 则在 `session/new` 时自动下发共享。内置 **Serena MCP**（支持 LSP 与 JetBrains IDEA 插件桥接）及 **Playwright MCP** 预置配置模板，按仓库一键启用即可获得符号级代码检索与浏览器巡检能力，无需自研多语言 LSP。**目标版本：`v0.1.1004`。**

* **FR-2.5 Artifacts 渲染与轻量 Spec 流程（P1/P2）**：在 `Vela` 通用模式下支持右侧画布渲染 Markdown 文档、Spec 方案、Mermaid 图表与轻量 HTML 预览；采用“轻重分流”原则——小改动直接对话或 Quick Spec 不设审批门禁，复杂需求可生成仓库内 `.vela/specs/<feature>/`（`requirements.md` + `design.md` + `tasks.md`，P1），并支持按任务依赖一键批量派发至多个 Worktree 并行执行（P2）。**目标版本：`v0.1.1005`（Artifacts 画布）；`v0.1.1006`（可选三段式 Spec 与多 Worktree DAG 派发）。归属说明：路线图将证据型产物挂在 1005 的 `Verify` 面板，Artifacts 画布随该能力归 1005。**

### FR-3 外部 ACP Agent 编排与协议兼容

* **FR-3.1 ACP 代理注册与探测（P0）**：兼容 ACP Registry 格式配置本地已安装的 ACP Agent，支持自定义启动命令、参数、环境变量与可用性自检。**目标版本：`v0.1.1001`（单个外部 ACP Agent 注册与启动）；`v0.1.1002`（可用性自检、ACP v1/v2 能力协商）；`v0.1.1004`（多外部 ACP Agent 自由切换）。**

* **FR-3.2 标准 ACP 生命周期与状态补齐（P0）**：完整支持 `initialize` 能力协商、`session/new`（强制传入绝对路径 `cwd`、`mcpServers` 与 `systemPrompt`）、`session/prompt`、`session/cancel`，以及 `session/load` / `session/resume` 恢复时主动重传完整 `additionalDirectories` 与 `systemPrompt`。**目标版本：`v0.1.1001`（`initialize`、`session/new`、`session/prompt`、审批回调与取消）；`v0.1.1002`（`session/load` / `session/resume` 恢复与完整上下文重传）。**

* **FR-3.3 结构化提问（Elicitation）支持（P0）**：原生渲染 ACP `elicitation/create` 发起的多选题与结构化表单卡片，点击即回传标准 JSON-RPC 响应。**目标版本：`v0.1.1002`。**

* **FR-3.4 运行中调度与跨 Agent 接力（P1/P2）**：支持执行中途排队下一条追问（Steer & Queue，P1）、同任务内移交另一 ACP Agent 接力（Handoff，P1）、同任务多模型并行竞速（Multi-run，P2）。**目标版本：`v0.1.1004`（Steer & Queue 交互）；`v0.1.1006`（Handoff 与 Multi-run 竞速）。归属说明：1004 是并行编排，1006 是多模型竞速。**

* **FR-3.5 逃生通道（P0）**：每个任务顶栏提供一键 `Open in IDE`（调起 IDEA / VS Code 打开当前 Worktree 目录）及右侧抽屉按需打开轻量终端的能力。**目标版本：`v0.1.1001` 不做 Shell；`v0.1.1002`（`Open in IDE` 与只读命令输出/日志查看，不是可交互终端）；`v0.1.1004`（可交互轻量终端）。归属说明：1001 MVP 只到 Diff 与提交，交互 Shell 需要会话与进程隔离的完整设计。**

### FR-4 结构化对话流与注意力调度

* **FR-4.1 极轻内联对话转录（P0）**：将 `session/update` 渲染为干净文档流，工具调用默认收敛为无边框内联灰字折叠行（如 `用了 4 个工具`、`运行测试 · 3.8s · 通过`），点击展开详情，拒绝原始终端滚屏与套娃卡片。**目标版本：`v0.1.1001`（基础转录与工具折叠）；`v0.1.1002`（长转录虚拟滚动与帧级消息合批）。**

* **FR-4.2 审批卡片化（P0）**：拦截 `session/request_permission`，在总览看板与对话流中统一渲染为暖奶油色审批卡片（`允许一次` / `本会话放行同类` / `拒绝并附说明`），支持 `Enter` / `Esc` 快捷键响应。**目标版本：`v0.1.1001`（仅会话转录内的审批卡，允许/拒绝与可见原因，不做总览看板）；`v0.1.1002`（三选项、超时恢复与完整审批流）；`v0.1.1004`（Mission Control 的 `NEEDS_YOU` 置顶审批）。归属说明：1001 不交付总览看板，Mission Control 归 1004。**

* **FR-4.3 五态任务状态机（P0）**：全局统一收敛为 `WORKING`、`NEEDS_YOU`、`VERIFYING`、`READY_FOR_REVIEW`、`SLEEPING/DONE` 五态；`NEEDS_YOU` 在任务列表顶部置顶高亮。**目标版本：`v0.1.1002`（任务列表）；看板（Mission Control）归 `v0.1.1004`。**

* **FR-4.4 Windows 原生通知、Today 动态流与定时例程（P0/P1/P2）**：仅在进入 `NEEDS_YOU`、`READY_FOR_REVIEW` 或任务异常失败时触发 Windows 11 原生 Toast 通知与任务栏角标计数（P0）；提供 `Today` 时间线汇总当日产出与审批记录（P1）；支持后台定时例程 Automations（如每日 PR 预审、每周依赖巡检）并将结果自动汇入 `Today`（P2）。**目标版本：`v0.1.1003`（Windows 11 Toast 与任务栏角标）；`v0.1.1005`（`Today` 动态流）；`v0.1.1006`（Automations）。**

### FR-5 代码审查与验证闭环

* **FR-5.1 三态合并 Diff 视图（P0）**：以任务创建时的 `base_ref` 为基准，合并展示“已提交 + 已暂存 + 未暂存 + 新增未追踪文件”的完整变更，支持文件切换、变更统计与行级查看。**目标版本：`v0.1.1001`（基础三态 Diff）；`v0.1.1002`（Diff 文件树、大文件按需加载）。**

* **FR-5.2 行级批注暂存与打包回传（P0）**：支持在任意 Diff 行添加多条批注并暂存至底部队列（如 `2 条审查意见 · 发送给 Agent`），一键打包文件路径、行号范围、代码片段与修改要求回传给对应 Agent 继续修改。**目标版本：`v0.1.1002`。**

* **FR-5.3 分级验收门禁、事件 Hooks 与自愈（P0/P1）**：按 `.vela.yaml` 定义执行 `fast / full` 分级测试、Lint、Typecheck 或构建命令并支持按变更路径（`when`）条件触发（P0）；支持 `.vela/hooks/` 确定性事件钩子（如文件变更自动 Lint、任务结束前 `PostTaskExec` 核对验收标准与文档漂移，P1），失败时自动提取报错摘要回喂 Agent 自修（可配置最大自动重试次数，P1）。**目标版本：`v0.1.1002`（`fast / full` 与 `when` 验收）；`v0.1.1005`（`.vela/hooks/` 事件钩子与失败摘要回喂自愈）。**

* **FR-5.4 证据型产物与前端可视化验收（P1/P2）**：右侧 `Verify` 面板除展示测试日志外，原生支持挂载 `${VELA_ARTIFACTS_DIR}` 产出的**证据型产物（Evidence Artifacts）**——包括 Playwright 巡检截图、Console 报错与 404 资源摘要（P1）；`v0.1.1006` 阶段按需演进内嵌预览与 **Design Mode**（点选页面 DOM 元素附带 HTML/CSS/局部截图直接发给 Agent 改样式，P2）。**目标版本：`v0.1.1005`（证据型产物）；`v0.1.1006`（内嵌预览与 Design Mode）。**

* **FR-5.5 AI 只读预审导读（P1）**：在人类开始审查大段 Diff 前，支持派发 `readOnly` 模式的独立 Verifier / Reviewer Agent 生成“变更导读 + 架构影响面 + 边界漏测与风险提示”。**目标版本：`v0.1.1005`。**

* **FR-5.6 Git 交付与合并前语义冲突检查（P0/P1）**：支持一键 Commit（可自动生成规范 Commit Message）、Push 与创建 PR/MR（P0）；合并前支持在临时集成区执行 `rebase + build + test`，拦截 Git 漏报的语义冲突（P1）。**目标版本：`v0.1.1001`（本地 Commit）；`v0.1.1005`（Push、创建 PR/MR 与合并前语义冲突检查）。归属说明：MVP 的交付边界是本地提交，远端操作涉及凭据与网络失败处理。**

### FR-6 容错回滚与语义协调

* **FR-6.1 Checkpoint 快照回滚（P0）**：每轮 `session/prompt` 前自动打轻量 Git 隐藏快照（`refs/vela/checkpoints/<task_id>/<turn>`），Agent 改歪时一键将工作区文件与会话状态回退至任意历史节点。**目标版本：`v0.1.1002`。**

* **FR-6.2 跨 Worktree 变更广播（P1/P2）**：当同仓库某个分支合并或修改了公共接口、类型定义或数据库迁移脚本时，自动生成简短变更摘要并同步给同仓库其他活跃 Agent，降低并行开发[“各自通过、合并即挂”的语义冲突率](https://arxiv.org/pdf/2609.25396)。**目标版本：`v0.1.1006`。**

* **FR-6.3 WIP 在制品软限流（P1）**：当待审查任务数超过阈值（默认 3 个）时给出温和提示，防止 Review 队列积压。**目标版本：`v0.1.1006`。**

### FR-7 上下文、规范与技能统一管理

* **FR-7.1 `AGENTS.md` 与 `SKILL.md` 统一纳管（P0/P1）**：遵循 `AGENTS.md`（仓库常驻规则）与 AAIF 开放标准 [`SKILL.md`](https://www.claude-code-lab.com/blog/claude-code-agent-skills-open-standard)（按需任务技能）分工；在 Vela 中维护一份规范与技能库，对自研内核原生加载，对外部 ACP Agent 自动同步或映射至 `.agents/skills/` 与 `.claude/skills/`。**目标版本：`v0.1.1001`（未信任仓库冻结第三方 `SKILL.md`）；`v0.1.1006`（统一规范/技能库与外部 ACP 映射）。归属说明：统一纳管涉及跨 Agent 规范同步，按 1006 高阶协调范围落位。**

* **FR-7.2 Markdown-first 双层记忆库与会话级开关（P1）**：采用纯 Markdown 文件作为唯一真相源（不引入黑盒向量库），分为**全局个人记忆**（`%USERPROFILE%\.vela\memory\`）与**项目级记忆**（`%USERPROFILE%\.vela\projects\<repo-id>\memory\`，不污染仓库 Git 树）；会话启动仅加载轻量 `INDEX.md` 索引，按需读盘取正文；在专属面板可视化编辑，并支持**按会话开关记忆抽取**（临时实验/脏调试一键关闭，防止记忆污染）；条目膨胀后仅叠加本地 SQLite FTS5 辅助检索。**目标版本：`v0.1.1005`。**

* **FR-7.3 外部仓库首次信任门禁（P0）**：打开从未信任的 Git 仓库（或 `.vela.yaml` 命令段内容哈希变更）时，默认禁用其中的 `setup`/`teardown`/`verify`、`.vela/hooks/` 与第三方 `SKILL.md`，展示预览并经用户显式点击“信任此仓库”后才启用。**目标版本：`v0.1.1001`（首次信任门禁与配置哈希）；`v0.1.1002`（信任扩展与配置变更重确认）。**

### FR-8 成本监控、审计回溯与一键体检

* **FR-8.1 行为审计记录（Flight Recorder，P0）**：在本地 SQLite 完整记录每个会话执行过的命令、修改过的文件、审批决策与耗时，支持按任务与时间检索回溯。**目标版本：`v0.1.1002`。**

* **FR-8.2 `vela doctor` 一键环境体检（P0/P1）**：CLI 与设置面板内置结构化体检工具，一键检测 Git 版本、Windows Junction 权限、WSL 连通性、已注册 ACP Agent 与预置 MCP 的 PATH/登录态、`velad` 端口及 SQLite 健康度。**目标版本：`v0.1.1003`（基础版 `vela doctor`，随桌面发布）；`v0.1.1004`（MCP 相关检查）；`v0.1.1005`（WSL 相关检查）。归属说明：doctor 按各能力所在版本分期补齐。**

* **FR-8.3 Token 与成本账本（P1）**：按任务、按 Agent、按天聚合 Token 消耗（显式区分 `cached_input` 与 `fresh_input` 并核算 KV-Cache 命中率）与估算费用，支持单任务预算上限预警与自动暂停。**目标版本：`v0.1.1005`。**

### FR-9 Windows 桌面端与 WSL 混合环境支持

* **FR-9.1 Windows / WSL 双环境切换（P0）**：侧边栏顶部提供执行环境切换器；Windows 本地仓库直接由宿主机 `velad` 运行，WSL 仓库由运行在 WSL 原生文件系统内的同源 `velad` 接管，前端通过 `localhost` 透明连接，规避跨文件系统 `/mnt/c` 与 `\\wsl$` 的 I/O 性能灾难。**目标版本：`v0.1.1005`。**

* **FR-9.2 Windows 桌面端原生体验（P0）**：Tauri 2 + WebView2 封装，采用 Windows 11 风格无边框顶栏（右上角极简 `— □ ×` 融入顶栏）、系统托盘后台常驻、启动自动拉起与健康守护 `velad`。**目标版本：`v0.1.1003`。**

## 4. 安全与权限审批策略矩阵

`git worktree` 仅提供目录隔离，**不构成操作系统级安全沙箱**。结合[三层安全防御模型](https://harden.run/guides/claude-code-permission-rules-vs-hooks-vs-sandboxing)、[Codex 四档沙箱与三值策略评估器](https://zenn.dev/suwash/articles/codex-app-server_20260514)以及[权限策略防篡改原则](https://arxiv.org/html/2611.32195)，Vela 采用“任务档位 + 统一 Policy Evaluator（`Allow / Ask / Deny`）”架构：

* **任务级执行档位**：支持在每个任务内显式切换 **`readOnly`（只读分析/写方案，先确认再动工）**、**`workspaceWrite`（默认，仅限当前工作区读写）**、**`externalSandbox`（外接 Docker/WSL 隔离）**。

| 风险等级 | 典型操作示例 | Policy Evaluator 默认裁决 | 可否被会话放行覆盖 | 
| ----- | ----- | ----- | ----- | 
| **L0 只读无害** | 读取当前 Worktree 内文件、`grep`/`glob`、`git status`/`git diff` | `Allow`（自动放行，静默折叠展示） | 不适用（默认允许） | 
| **L1 本地可逆** | 修改当前 Worktree 内源码、运行本地单测 / Lint / Build | `Ask`（支持“本会话放行同类”；操作前自动打 Checkpoint，Checkpoint 属 `v0.1.1002`；1001 仅审批与放行） | 允许在当前会话内临时放行 |
| **L2 高影响状态变更** | 数据库迁移（如 `prisma migrate`）、安装新依赖、`git push`、外部 HTTP 请求 | `Ask`（强制进入 `NEEDS_YOU` 弹审批卡片逐次确认） | 仅允许单次明确放行 | 
| **L3 不可逾越红线（Hard Deny）** | 读取 `~/.ssh` / 凭据目录、写入 Worktree 外路径、`rm -rf` 根目录、`git push --force` | `Deny`（默认硬拦截并显式告警） | **严禁**被任何单次审批回复或模型输出删除/放宽 | 

**两条安全硬红线**：

1. **策略来源隔离**：本地操作者设定的全局 `Deny` 红线（`operator_policies`）与单次任务的临时授权（`session_grants`）严格分表存储；审批卡片只能响应当前挂起请求，无权修改或删除 Operator Policy。

2. **禁止静默拦截死锁**：参考 Codex Windows 端的真实踩坑教训，Policy Evaluator 每次返回 `Ask` 或 `Deny` 时，必须**强制向前端显式透传命中的规则名与原因**，严禁静默拒绝而不弹窗导致会话假死。

## 5. 非功能需求规格（Non-Functional Requirements）

NFR 为跨版本验收基线；各阶段只对其对应 FR 与路线图 DoD 负责，不表示 `v0.1.1001` 需一次性满足全部 NFR。

### NFR-1 性能与渲染流畅度

* **多并发 60fps 流畅度**：同时运行 5 个以上高频流式输出文本与工具日志的 Agent 时，前端必须保持 60fps 不掉帧（要求增量消息批渲染节流、长对话虚拟滚动、大 Diff 文件懒加载）。

* **低交互延迟**：切换任务、展开折叠工具行、弹出审批卡片的本地响应延迟 `< 100ms`；大仓库（数万级文件）下的 Git Status 与 Diff 计算必须全异步执行并带防抖缓存，不阻塞 `velad` 事件循环。

* **冷启动耗时**：Windows Tauri 桌面端冷启动 `< 1.5s`，`velad` 就绪 `< 1s`。

### NFR-2 资源占用与休眠控制

* **低基础内存开销**：Tauri 2 桌面壳 + `velad` 空载常驻内存控制在 **250MB 以内**。

* **Worktree 休眠（Sleep / Wake）**：支持手动或按闲置时长自动休眠不活跃的工作区，释放文件监听器与空闲 Agent 子进程，仅保留 SQLite 状态与 Git 分支，点开时秒级恢复。

### NFR-3 可靠性、保活与崩溃恢复

* **UI 与运行时解耦**：关闭窗口、刷新浏览器或 WebView 重载时，后台 `velad` 与所有 ACP 子进程继续运行；客户端重连后按事件序号 `after_seq` 增量补齐断线期间的输出与审批请求。

* **本地存储防损坏**：SQLite 强制开启 WAL 模式防并发写锁；关键配置采用“写临时文件 + 原子重命名”；`velad` 使用 PID 锁文件严格防止双开冲突。

* **异常兜底**：准确检测 ACP 子进程崩溃、超时卡死与孤儿进程，自动更新任务状态并提供一键重启与会话恢复。

### NFR-4 Windows 专项工程兼容性

* **短路径防超限**：受管 Worktree 统一存放于短路径（如 `%USERPROFILE%\.vela\wt\<short-id>`），避免触发 Windows 260 字符路径上限或空格/中文路径解析异常。

* **全链路 UTF-8**：所有子进程、Shell 验收命令与 JSON-RPC stdio 强制使用 UTF-8 编码，彻底杜绝 Windows 默认 GBK 造成的中文乱码。

* **换行符一致**：三态 Diff 遵循仓库 `.gitattributes` 与 `core.autocrlf`，避免 CRLF/LF 导致的整文件假变更。

* **高分屏 DPI 适配**：在 Windows 100% / 125% / 150% / 200% 缩放比例下字体、1px 细线边框与图标保持锐利不模糊。

### NFR-5 协议演进与缓存友好性

* **ACP 版本隔离层**：前端与核心状态机只消费 Vela 内部归一化事件流，不直接耦合 ACP 原始报文结构；通过 `initialize` 能力协商同时平滑适配 ACP v1 与 v2。

* **KV-Cache 稳定前缀红线（自研内核）**：`System Prompt → 固定排序工具 Schema → 仓库 AGENTS.md` 严格保持 Append-Only 不变；严禁在前缀注入实时时间戳或动态状态（统一追加在最新 `user` 消息尾部）；工具清理采用水位线批量处理，保障多轮编码的高缓存命中率。

### NFR-6 可用性与低认知负荷

* **键盘优先**：全局命令面板（`Ctrl+K`）支持纯键盘模糊跳转任务、审批队列、切换 `Vela / Agents` 模式与休眠工作区。

* **智能滚动吸附**：流式输出时默认贴底滚动；一旦用户向上滚动翻看历史记录，立即解除自动滚底并浮出轻量“回到底部”按钮，绝不抢占滚动条。

* **抗通知疲劳**：中间工具调用全程静默折叠，仅对 `NEEDS_YOU`、`READY_FOR_REVIEW` 与异常失败触发系统 Toast。

### NFR-7 可诊断性与可维护性

* **三类独立轮转日志**：将 `velad` 系统日志、**ACP 原始 JSON-RPC 往返抓包日志**、Git/验收命令执行日志分文件落盘并按大小自动轮转。

* **一键脱敏诊断**：结合 `vela doctor` 体检报告，支持在设置中一键打开日志目录、查看指定会话的原始协议事件流，或导出自动剔除 API Key/Token 的诊断压缩包。

## 6. 前端信息架构与视觉交互规范（UI/UX Spec）

### 6.1 视觉风格：Alma 纸感温润极简

* **浅色优先（后续补深色模式）**：侧边栏采用极轻暖灰（`#F7F7F6`），主画布纯纸白（`#FFFFFF`），审查抽屉微暖白（`#FAFAFA`），层间仅用 `1px` 低对比度细线分隔，克制使用阴影。

* **严格状态语义色（全站唯一高饱和区）**：

  * `Needs You`：暖琥珀橙（配 `#FDF8F0` 暖奶油审批卡片与深炭黑主按钮）

  * `Working`：柔和靛蓝

  * `Verifying`：青色

  * `Ready for Review`：柔和翠绿

  * `Failed / Conflict`：柔和玫红

  * `Sleeping`：低饱和灰

* **排版与字号**：无衬线现代字体（`Inter` / `Microsoft YaHei UI`）配等宽代码字体（`JetBrains Mono` / `Cascadia Code`），全局数字（端口、耗时、Token、Diff 行号）启用 `tabular-nums`。

### 6.2 三态空间布局与页面流转

1. **全局单侧栏（约 `220px`，可一键彻底收起）**

   * 顶行：侧栏折叠图标、历史前进/后退、搜索、新建。

   * 环境与模式切换：`Windows 本地 / WSL ▾` + 双段胶囊 **`Vela` | `Agents`（带琥珀色待审批角标）**。

   * 列表区：按项目文件夹分组，极简单行标题 + 相对时间；底部收敛设置与归档。

2. **`Vela` 通用模式（纸感纯净对话态）**

   * 居中宽裕纯白画布（最佳阅读宽度 `760px–840px`），工具调用以无边框内联灰字行折叠展示。

   * 底部悬浮圆角输入框：支持 `@引用文件`、`/使用命令`（含 `/status`、`/compact`）、推理强度与模型路由选择。

   * 右侧默认留白，仅在生成 Spec / Artifacts 或查看文件时滑出抽屉。

3. **`Agents` 编码模式 — 一级总览（Mission Control 宽屏看板）**

   * 顶部 `NEEDS YOU` 宽幅暖奶油卡片支持**原地直接审批命令**；下方两列铺开 `WORKING` 与 `READY FOR REVIEW` 卡片，全盘进度一目了然。

4. **`Agents` 编码模式 — 二级专注（零侧栏双栏审查态）**

   * 点进具体任务后呈现“左对话 + 右 `Diff / Verify / Shell`”双栏；点击左上角（或按 `Ctrl+B`）收起侧边栏即可获得 100% 宽度的沉浸审查空间。

   * 顶栏保留面包屑（`← Agents / 分支名 ▾`）、执行档位切换（`Read-Only / Write`）、端口徽章、Checkpoint 入口与 `Open in IDE`。

   * 右侧 Diff 面板支持行级悬浮 `+` 写批注，多条意见汇入底部深炭黑悬浮胶囊一键打包发回 Agent；`Verify` 面板支持展示测试日志与证据型产物（截图/报错摘要）。

### 6.3 品牌标识与开源高定制组件库规范

* **品牌标识（已定稿：方案 04 纸感折面几何 V）**：采用暖炭灰与浅石灰的立体折面几何 `V` 徽标，契合纸感温润界面，在 Windows 桌面大图标与 `16px` 系统托盘图标下均保持清晰锐利。

* **核心 UI 组件库（复制源码、100% 样式掌控）**：

  * Vue 3 栈下选用 **`shadcn-vue`**（基于 **Reka UI** 无样式无障碍原语 + **Tailwind CSS**，组件源码直接落入本地仓库，彻底摆脱黑盒主题覆盖痛苦；若未来切换 React 栈则平滑对应原版 **`shadcn/ui`**）。

  * **克制动效原则**：明确**不引入** Aceternity UI 这类偏向营销落地页的炫技动效库，全站交互仅保留 `120ms–180ms` 的轻量过渡。

* **配套专项开源能力**：图标统一使用 **Lucide Icons**（`1.5px` 细线风格）；长对话流虚拟滚动选用 **TanStack Virtual**；代码高亮与三态 Diff 渲染选用 **Shiki** + **Monaco Diff / Diff2Html**。

### 6.4 核心页面组件映射与交互状态规范（面向 `shadcn-vue`）

为方便前端研发直接对照 `shadcn-vue` 组装界面，核心业务组件与基础原语映射如下：

| 业务模块 / 组件 | `shadcn-vue` 原语与专项库 | 核心交互与定制要点 | 快捷键 | 
| ----- | ----- | ----- | ----- | 
| **全局侧边栏**（`AppSidebar`） | `Collapsible` + `Select` + `Tabs`（胶囊）+ `ScrollArea` | 顶部 `Windows/WSL` 切换、`Vela | Agents` 切换与待审批角标；支持一键彻底收起 | `Ctrl+B` | 
| **全局命令面板**（`CommandPalette`） | `Command`（`Dialog` + 模糊检索） | 跨仓库/任务/待审批项秒切、触发 `/compact`、休眠工作区与运行 `vela doctor` | `Ctrl+K` | 
| **极轻对话转录流**（`TranscriptStream`） | `TanStack Virtual` + 无边框 `Collapsible` | 工具调用默认灰字内联折叠；流式输出贴底吸附，上滑即停并浮出“回到底部”胶囊 | — | 
| **悬浮输入框**（`ComposerBox`） | `Textarea` + `Popover`（`@` / `/` 补全）+ `Select` | 选择模型路由与推理强度；运行态切换为停止/排队；支持拖拽文件与粘贴截图 | `Enter` / `Shift+Enter` | 
| **审批与提问卡片**（`ApprovalCard` / `ElicitationCard`） | `Card`（`#FDF8F0` 暖奶油定制）+ `Button` + `RadioGroup` | `允许一次` / `本会话放行同类` / `拒绝并附说明`；L3 硬拦截态强制展示规则名与原因 | `Enter` 允许 / `Esc` 拒绝 | 
| **总览看板**（`MissionControlView`） | `Card` + 语义色 `Badge` + `DropdownMenu` | 顶部 `NEEDS YOU` 原地审批，下方两列铺开 `WORKING` 与 `READY FOR REVIEW` | — | 
| **双栏审查工作台**（`FocusSplitWorkspace`） | `ResizablePanelGroup` + `Tabs` + `Shiki / Monaco Diff` + `Popover` | 左对话右 `Diff / Verify / Shell` 可拖拽分栏；Diff 行级 `+` 批注汇入底部深炭黑胶囊打包回传；`Verify` 支持日志与证据截图灯箱（`Dialog`） | `Ctrl+\` 开关审查栏 | 
| **Checkpoint 与信任门禁**（`CheckpointPopover` / `RepoTrustDialog`） | `Popover` + `AlertDialog` | 按轮次展示快照与变更摘要，回滚前二次确认；首次打开未信任仓库弹窗预览 `.vela.yaml` 命令 | — | 

**关键边界状态规范**：

* **空态（Empty）**：首次启动未注册仓库时展示纸感极简引导（添加本地仓库 + 一键体检）；无待审批项时隐藏顶部 `NEEDS YOU` 区块，避免空框占位。

* **断线重连态（Reconnecting）**：`velad` 重启或 WSL 休眠导致 WebSocket 断开时，顶栏右侧仅浮现轻量琥珀色状态条（`正在重连 velad...`），连上后按 `after_seq` 静默补齐事件，不弹窗打断阅读。

* **超长内容保护态**：单次工具输出超限或单文件 Diff 超过 2,000 行时默认折叠，提供“展开完整内容”或 `Open in IDE` 入口，死守 60fps 渲染红线。

## 7. `.vela.yaml` 全栈环境契约规范

`.vela.yaml` 提交到 Git 保存仓库共享约定，个人本机敏感配置或路径覆盖写入 `.gitignore` 忽略的 `.vela.local.yaml` 并做深度合并。

### 7.1 标准配置契约（Java/Spring + Vue/Vite 示例）

```
version: 1

worktree:
  # Windows 优先创建 Directory Junction，WSL 创建 symlink；严禁共享 target/ 或 build/
  sharedDirectories:
    - frontend/node_modules
  copyFiles:
    - backend/src/main/resources/application-local.yml
    - frontend/.env.local

isolation:
  ports:
    BACKEND_PORT: { base: 18080 }      # 按 VELA_SLOT 递增分配并做 TCP 占用顺延
    FRONTEND_PORT: { base: 15173 }
  env:
    SERVER_PORT: "${BACKEND_PORT}"
    VITE_API_TARGET: "http://127.0.0.1:${BACKEND_PORT}"
    DB_SCHEMA: "vela_${VELA_TASK_ID}"

lifecycle:
  setup:
    - name: "初始化隔离 Schema"
      run: "psql -c \"CREATE SCHEMA IF NOT EXISTS ${DB_SCHEMA};\""
      optional: true
  teardown:
    - name: "清理隔离 Schema"
      run: "psql -c \"DROP SCHEMA IF EXISTS ${DB_SCHEMA} CASCADE;\""

verify:
  fast:
    - name: "前端类型与规范检查"
      cwd: "frontend"
      when: ["frontend/**"]
      run: "pnpm typecheck && pnpm lint"
      timeoutSec: 120
    - name: "后端增量编译"
      cwd: "backend"
      when: ["backend/**"]
      run: "mvn test-compile -q"
      timeoutSec: 180
  full:
    - name: "后端单元测试"
      cwd: "backend"
      when: ["backend/**"]
      run: "mvn test -Dspring.datasource.hikari.schema=${DB_SCHEMA}"
      timeoutSec: 600
    - name: "前端构建"
      cwd: "frontend"
      when: ["frontend/**"]
      run: "pnpm build"
      timeoutSec: 300
    - name: "UI 证据巡检（产物落盘至 VELA_ARTIFACTS_DIR）"
      cwd: "frontend"
      when: ["frontend/**"]
      run: "pnpm test:e2e --output=${VELA_ARTIFACTS_DIR}"
      optional: true


```

### 7.2 全栈避坑与跨平台约定

* **按变更路径（`when`）条件触发**：执行 `verify` 前以 `git diff --name-only <base_ref>` 匹配 `when` 规则，改前端绝不白跑 Maven 全量单测。

* **跨平台覆盖**：支持在任意命令条目声明 `os: windows | linux` 处理宿主机与 WSL 差异，全链路强制 UTF-8 环境变量。

* **证据目录自动挂载**：`${VELA_ARTIFACTS_DIR}` 内的 PNG/WebP 截图与控制台报错摘要由 `Verify` 面板自动扫描呈现。

## 8. `velad` 本地数据模型与事件流契约

### 8.1 SQLite 核心表边界（WAL 模式）

| 数据表 | 核心职责 | 关键约束 | 
| ----- | ----- | ----- | 
| `repositories` | 注册仓库、环境（`windows` / `wsl:<distro>`）、默认基线分支 | 记录 `.vela.yaml` 可执行段哈希 `trusted_config_hash`，变更即重新触发信任门禁 | 
| `tasks` | 任务状态机（五态）、模式（`vela` / `agents`）、执行形态（`worktree` / `local`）、执行档位、引擎 ID | 持有槽位 `slot`、分配端口 JSON、短路径 Worktree；绑定的 Job Object 标识在 `v0.1.1003` 随 Rust 实现增列，1001/1002 不建 |
| `sessions` | 会话元数据、当前模型路由、推理强度、记忆抽取开关、最新已读/已确认事件游标 | 与 `tasks` 一对一或一对多（支持同任务 Handoff 换引擎接力） | 
| `events` | **唯一归一化事件账本**（聊天增量、工具折叠、审批请求/决策、Elicitation、验收与状态流转） | 每条事件分配单调递增序号 `seq`，支持断线重连按 `after_seq` 精确补齐 | 
| `checkpoints` | 每轮 `session/prompt` 前的轻量 Git 快照记录 | 绑定 `refs/vela/checkpoints/<task_id>/<turn>` 与对应 `event_seq`，支持工作区与会话同步回滚 | 
| `operator_policies` | 全局不可逾越安全红线（L3 `Deny` 规则集） | **物理隔离表**，任何审批卡片或模型输出无写入权限 | 
| `session_grants` | 单会话临时放行规则（仅限 L1 本地可逆操作） | 绑定 `session_id`，会话结束或任务清理时自动失效 | 
| `audit_logs` & `usage_ledger` | Flight Recorder 命令/文件审计记录与 Token 成本账本 | 显式拆分 `cached_input_tokens`、`fresh_input_tokens`、`output_tokens` 核算缓存命中率 | 

### 8.2 归一化内部事件流与通信边界

* **协议隔离层**：无论是自研 Vela Agent 还是外部 ACP v1/v2 Agent，统一由 `velad` 适配器翻译为 9 类内部标准事件（`message.delta`、`tool.call`、`tool.result`、`permission.request`、`permission.decision`、`elicitation.request`、`verify.result`、`checkpoint.created`、`task.state_changed`），前端零耦合原始 ACP 报文。

* **本地通信协议**：前端与 `velad` 走 **HTTP REST（状态查询、审批提交、Diff 拉取、Checkpoint 回滚）+ WebSocket 增量事件流（带 `after_seq` 续传与心跳保活）**；关闭窗口或刷新 WebView 仅断开前端订阅，后台任务与 SQLite 落盘全程不中断。

## 9. 分版本迭代路线与 V0.1 验收标准

完整范围、任务清单与各版 DoD 以 [ROADMAP.md](../../../../ROADMAP.md) 及 [v0.1.1001](../../../roadmap/v0.1.1001.md)–[v0.1.1006](../../../roadmap/v0.1.1006.md) 为唯一事实源；本节只汇总需求归属，不另立版本范围。

* **`v0.1.1001`（Windows Web MVP）**：Windows 本地 `velad` + SQLite WAL + 单仓隔离 Worktree + 一个外部 ACP Agent + 归一化事件流与续传 + 基础审批拦截（仅对话流） + Diff + 本地提交 + 仓库信任 + 本地鉴权。浏览器 Web 版先行，不交付自研内核、桌面壳、Mission Control、Shell 与 WSL。
* **`v0.1.1002`（完整 Web 闭环与可选 Herdr Core PoC）**：多仓与 `Worktree / Local` 双模式、Elicitation、刷新/断线续传/重启恢复、三选项审批、`Diff / Verify / 只读 Shell 输出与日志查看` 工作台（非交互终端）、行级批注回传、Checkpoint 回滚、Web 发布入口与性能回归；Herdr Core 仅做可选只读观察 PoC。
* **`v0.1.1003`（Rust 桌面壳与 Windows 原生加固）**：Tauri 2 + WebView2 桌面端、托盘/Toast/任务栏角标、全局快捷键、Rust Job Object 进程树回收、DPAPI 凭据接口与基础版 `vela doctor`。
* **`v0.1.1004`（双引擎与并行编排）**：自研 `vela-agent` 内核、`Vela | Agents` 双模式、Mission Control 的 `NEEDS_YOU` 原地审批、多 Worktree 并发与 Sleep / Wake、Steer & Queue、可交互轻量终端、统一 MCP Client、多外部 ACP Agent 切换与可选 Herdr 只读观察。
* **`v0.1.1005`（WSL 混合环境与质量闭环）**：Windows / WSL 双环境、验收失败摘要回喂自愈、`.vela/hooks/`、证据型产物与 Artifacts 画布、AI 只读预审、合并前语义冲突检查、Push/PR/MR、Markdown-first 记忆库、Token 成本账本、`Today` 与深色模式。
* **`v0.1.1006`（高阶智能协调）**：可选三段式 Spec 与多 Worktree DAG、跨 Worktree 变更广播与 WIP 软限流、Handoff 与 Multi-run、统一规范/技能库与外部 ACP 映射、内嵌预览与 Design Mode、后台 Automations。该版为远期规划，DoD 待定。
