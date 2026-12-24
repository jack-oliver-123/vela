# Vela ADE 能力对照与验收账本

核对日期：2026-12-24。代码基线：远端 `main` 的 `91e0e35`（Tauri 2 + React；旧基线 `fd735ff` 的本地集成快照已被取代，不再作为现状依据）。下表已并入文末各历史批次的结论：批次章节只保留当时的证据与测试计数，计数仅代表该批次时点、不是当前基线的测试总数；表格与批次章节不一致时以本表为准。参考的两张图是 ADE 项目名录，不提供逐项功能证据；下表只记录能用官方文档或官方源码说明核对的能力。未覆盖名录里的每个项目，亦不将截图中的星数、活跃度或协议版本当作测试结果。

**状态读法：** **无头已验** = 该项有 [生产 React 实际交互 + Tauri IPC 替身](../apps/web/tests/README.md) 或明确注明的真实 Git 测试。**源码核对/部分** = 入口、核心或测试存在，未证明整条路径通过。**未做** = 在基线中未见该产品能力；**排除** = 本阶段工程约束明确不做。以上都不等于 Windows WebView2、真实外部 Agent、WSL2、系统托盘或 GitHub 实服通过。竞品功能以其官方描述为参照，未在本轮安装逐项实测。本轮更新只做代码与文档的静态核对，未在本机复跑测试套件（测试以 CI 为准）；文末各批次的 Vitest / Chromium / Rust 计数均为历史时点记录，不得相加或当作当前基线结果。

## A. 任务与编排

| 功能面 | 同类参照 | Vela 基线与剩余验收 |
| --- | --- | --- |
| A1 项目、Agent、工作位置一起选择 | [T3 Code：线程与工作树](https://t3.codes/docs/thread-sidebar) | **无头已验**：启动选择透传，首轮失败在原任务重试、不会重复创建。仍需真实 Windows worktree 启动成功与失败两条路径。 |
| A2 创建前的任务计划、人工确认再执行 | [Warp：本地 Agent](https://docs.warp.dev/agents/) · [Agent Orchestrator](https://github.com/OrchestratorInc/agent-orchestrator) | **部分补齐**：[任务计划](../apps/web/src/components/TaskPlanDialog.tsx)可手写目标、步骤和验收条件，审阅完整消息后只应用本地草稿，另行点击「开始会话」才创建和发送；取消不派发、失败保留计划。仍无自动规划、确认版本管理及从计划拆出多个任务/调度的工作流，不能把提示词、审批卡或工具事件当成可审阅的任务计划。 |
| A3 项目分组、会话收藏和多项目切换 | [Orca：工作树](https://orca.dev/docs/model/worktrees) · [Zed：并行线程](https://zed.dev/docs/ai/agent-panel) | **无头已验**：项目分组、紧急项、收藏刷新后恢复；收藏按当前数据环境隔离。未做跨环境同步或多仓库共享任务上下文。 |
| A4 搜索与键盘跳转 | [Orca：Quick Open/Jump Palette](https://orca.dev/docs/model/quick-open) · [T3 Code：键位](https://t3.codes/docs/keybindings) | **无头已验一部分**：侧栏按会话、仓库和分支搜索，Enter 打开；另有应用内快捷跳转（[quickSwitch](../apps/web/src/lib/quickSwitch.ts)，Control/Command+K，含当前环境与项目内的最近会话记录，见文末批次）。仍无系统级快捷键、用户自定义键位或跨应用文件搜索。 |
| A5 跨会话待办和审批入口 | [VS Code：Agents Inbox](https://code.visualstudio.com/docs/agents/run/sessions/organize-sessions) | **无头已验**：面向真实待处理状态的路由、验收失败/审查跳转、断连不假报空；键盘拒绝确实发 `deny`。收件箱本身不会替用户批准；实际待审会话数超过 3 时另有柔性提示（见文末批次）。尚无搁置/延后、桌面通知和活动订阅。 |
| A6 并行工作区及作业隔离 | [Orca：工作树](https://orca.dev/docs/model/worktrees) · [Paseo：Git Worktrees](https://paseo.sh/docs/worktrees) | **源码核对/部分**：内核有受管工作树、端口槽位、审批与事件隔离；有五任务测试。前端无头验证会话快切，不能代替真实多任务端口回收或 Windows Job Object。 |
| A7 多 Agent 选择、配置、协议握手 | [Zed：External Agents](https://zed.dev/docs/ai/external-agents) · [Emdash Classic：多 Agent](https://github.com/generalaction/emdash) | **无头已验一部分**：逐项参数精确保留 Windows 路径、空参数、引号，重试探测不重复注册；[核心](../crates/vela-core/src/lib.rs) 有模拟 ACP 拒绝/允许/Diff/提交用例。未用真实登录账户跑连接、非 ASCII 流式消息及恢复。 |
| A8 主子 Agent、团队协作与依赖 | [Agent Orchestrator](https://github.com/OrchestratorInc/agent-orchestrator) | **规划层已实现、执行未做**：可写角色与依赖、草稿按环境和仓库保存，真实 Rust 从同一份计划稳定分层并拒绝环，另有离线调度恢复演练（见文末批次）；角色只是计划标签，不指定真实 Agent，无自动拆分、生产派发、调度副代理或收割任务结果。沿用 [1013](roadmap/v0.1.1013.md)、[1014](roadmap/v0.1.1014.md)、[1015](roadmap/v0.1.1015.md) 的路线，不因当前开发过程有子代理而勾选。 |
| A9 消息队列、引导与停止 | [T3 Code：消息与上下文](https://t3.codes/docs/composer) | **源码核对/部分**：[UI](../apps/web/src/components/ChatView.tsx) 与 [内核队列](../crates/vela-core/src/queue.rs) 有 prompt/steer/queue/stop；模拟真实 IPC 事件形状验了排队→交接→确认、取消标未发送、送达未知不假报成功，Rust 持久恢复（`queue::recover`）已用生产 SQLite schema 反复重开验证（见文末批次）。待验收真实 ACP 在中断、排队与恢复时不丢、不重放。 |
| A10 任务休眠、唤醒、程序重启恢复 | [Orca：Agents & Sessions](https://orca.dev/docs/model/agents-sessions) · [Zed：Agent Panel](https://zed.dev/docs/ai/agent-panel) | **源码核对/部分**：[核心](../crates/vela-core/src/lib.rs) 有休眠释放槽位、唤醒重查工作树/信任、启动恢复用例；Linux 临时仓库中休眠保留未提交文件、关闭重开仍休眠、配置变更拒绝唤醒已验证，生产 React 禁止重复休眠/唤醒操作（见文末批次）。Windows 前台强退、Job Object、外部 Agent 重新加载仍未验。 |
| A11 独立终端与终端会话生命周期 | [Warp：Terminal/Agent 模式](https://docs.warp.dev/agents/local-agents/interacting-with-agents/terminal-and-agent-modes/) · [Orca：标签与分屏](https://orca.dev/docs/model/tabs-panes-splits) | **源码核对/部分**：[UI](../apps/web/src/components/ReviewView.tsx) 上可打开、送入命令、读快照及关闭；[核心](../crates/vela-core/src/terminal.rs) 有后端。Chromium 模拟 IPC 已验逐键、方向键、Ctrl+C、中文组合输入不重复、拒绝多行粘贴、读错误恢复（见文末批次）。仍不等于完整 VT 终端：快照不能证明颜色、备用屏及完整滚屏；未实测 Windows 输入法、PowerShell/ConPTY、动态尺寸与 Job 回收。 |
| A12 MCP 服务、工具权限与记忆 | [Zed：Agent Settings](https://zed.dev/docs/ai/agent-settings) · [Paseo：MCP](https://paseo.sh/docs/mcp) | **源码核对/部分**：[设置](../apps/web/src/components/SettingsDialog.tsx) 可管理 MCP、操作策略和文本记忆；内核将全局策略与会话授权分开；另有已交付的 stdio MCP Server（[mcp_server](../crates/vela-core/src/mcp_server.rs)，默认只读、显式启用 `prompt_send`）。每个外部工具的 live 路径、敏感数据边界和异常恢复需单测；不把 MCP 等同于自研 LSP。 |
| A13 从指定基准分支创建工作树 | [T3 Code：线程与工作树](https://t3.codes/docs/thread-sidebar) · [Vibe Kanban：工作区启动](https://github.com/BloopAI/vibe-kanban/blob/main/docs/getting-started.mdx) | **已实现并验收（本地）**：可选择当前仓库实际存在的本地基准分支（[workspace](../crates/vela-core/src/workspace.rs) 校验本地分支、拒绝远端引用/标签/表达式），默认仍为 HEAD，不自动切换主仓库或取远端引用；真实 Git 临时仓库验证了不同基准、信任、错误引用、默认 HEAD 及原分支和脏文件不变（见文末批次）。生产 supervisor、Windows 与真实 WSL 未据此勾选。 |

## B. 审查、验收与交付

| 功能面 | 同类参照 | Vela 基线与剩余验收 |
| --- | --- | --- |
| B1 Git Diff 浏览、查找与跳文件 | [Emdash：Diff View](https://emdash.com/docs/diff-view) · [Warp：Code Review](https://docs.warp.dev/code/code-review/) | **无头已验**：按路径查找、中文文件名真实 Git 测试、快速切换和乱序刷新不误显示。按行评论草稿见 B2，仍非能联系具体改动分块并直接发送的审查器。 |
| B2 针对行/文件反馈给 Agent | [Vibe Kanban：审查代码](https://github.com/BloopAI/vibe-kanban/blob/main/docs/reviewing-code.mdx) | **部分补齐**：[行审查草稿](../apps/web/src/components/InlineReviewDrafts.tsx)可按相对路径与旧/新行锚定增删改评论、显式复制，并预览后附到同一会话的本地消息草稿（非空草稿需显式追加，Diff/源评论/目标草稿变化后旧预览失效，撤销恢复原文）；[核心](../crates/vela-core/src/delivery.rs) 另支持授权后整段审查。不自动发送给 Agent、不写 GitHub PR 评论，真实 Agent 发送未验。 |
| B3 检查点、回滚及真实提交 | [Zed：Agent Panel](https://zed.dev/docs/ai/agent-panel) | **源码核对/部分**：[核心 Git 工作区](../crates/vela-core/src/workspace.rs) 有预览和提交状态校验，UI 有检查点/恢复入口；临时真实 Git 仓库已验过期预览拒绝、脱离原分支拒绝回退、ignored 路径冲突拒绝、自动备份恢复等，前端刷新 Diff 即撤销旧预览（见文末批次）。真正 Windows 下的并发修改、路径大小写与回滚后产物一致性未验。 |
| B4 本地验收、强制/可选步骤、证据 | [Vibe Kanban：任务执行](https://github.com/BloopAI/vibe-kanban/blob/main/docs/core-features/monitoring-task-execution.mdx) | **无头已验一部分**：收件箱能跳失败验收，转录测试覆盖归一化步骤；[核心](../crates/vela-core/src/jobs.rs) 执行真实命令和产物。历史验收轮次与证据已可手选旧轮且不被新轮替换、空产物零查询、缺件明确报错，核心 Base64 契约验了真实图片格式与损坏图（见文末批次）。不含完整图片画廊、缩略图/大文件传输；真实 Windows 产物生成与隔离命令仍待验。 |
| B5 本地交付摘要和复制 | [Emdash：任务](https://emdash.com/docs/tasks) | **无头已验**：通过真实 Vela 前端复制摘要；不复制原始 Diff 和绝对路径，不冒充远端 CI。资产、审批与发布记录并无自动附带。 |
| B6 有授权地开草稿 PR/MR | [Vibe Kanban：工作区交付](https://github.com/BloopAI/vibe-kanban/blob/main/docs/getting-started.mdx) | **源码核对/部分**：[核心](../crates/vela-core/src/delivery.rs) 已有权限请求、推送与 `gh`/`glab` 草稿流程。当前阶段不执行远端写入，不把源码存在视作托管服务、权限或回滚已验。 |
| B7 当前 PR HEAD 的远端 CI | [Emdash：CI/CD Checks](https://emdash.com/docs/ci-checks) | **已实现（只读公共 PR）**：[GitHubChecks](../apps/web/src/components/GitHubChecks.tsx) 与[桌面端查询](../apps/desktop/src/github_checks.rs)支持用户明确点击后按 PR 当前 HEAD 查询 check runs 与 commit statuses，打开面板不联系远端，区分无检查、未查询、失败与不完整结果；同一解析代码已用 Linux 测试传输读真实公共 PR 核对（见文末批次）。Windows Tauri 原生传输未实连；私有仓库授权、GitLab、自动查询/持续订阅与远端写操作未做。 |
| B8 集成分支与本地发布门槛 | [Vibe Kanban：工作区交付](https://github.com/BloopAI/vibe-kanban/blob/main/docs/getting-started.mdx) | **源码核对/部分**：[核心](../crates/vela-core/src/delivery.rs) 有经审批的临时 rebase/build/test，另有只读本地集成预检（目标分支、未包含提交、build/test 配置，未信任/读错/过时结果不报就绪，不执行授权，见文末批次）；[ADE 工作流](../.github/workflows/ci.yml) 有无头门槛。目标分支保护、冲突和失败回收须独立验证。 |
| B9 每工作区应用预览与设计反馈 | [Orca：Per-worktree browser](https://orca.dev/docs/browser/overview) | **未做同等产品面**。现有 MCP 不等于原生每任务浏览器、元素点选或浏览器视图状态隔离。由 [1020](roadmap/v0.1.1020.md) 跟踪视觉反馈，不为验收占用用户桌面。 |

## C. 平台能力与范围边界

| 功能面 | 同类参照 | Vela 基线与剩余验收 |
| --- | --- | --- |
| C1 系统托盘、恢复快捷键、WSL2 | [Orca：运行形态](https://orca.dev/docs/ways-to-run) | **源码核对/部分**：[桌面壳](../apps/desktop/src/main.rs) 与 [WSL 桥](../crates/vela-core/src/bridge/windows.rs) 有实现。真实托盘/全局快捷键、断开 WSL 后重连、唤醒/多显示器缩放都不由 Chromium 证明；仅在隔离 Windows 环境验。 |
| C2 多窗、终端/编辑/Diff 分屏 | [Orca：标签与分屏](https://orca.dev/docs/model/tabs-panes-splits) | **未做完整流程**。现有聊天与单个审查面板不等于通用窗格管理；仅单个已有审查区可键盘/指针调宽、窄窗堆叠且不重建终端节点（见文末批次）。短期优先单侧栏快速跳转而非另造窗口系统。 |
| C3 手机远程或 Relay、SSH 对端工作区 | [Paseo：Connectivity](https://paseo.sh/docs/connectivity) · [Emdash：Remote Projects](https://emdash.com/docs/remote-development/remote-projects) | 手机/远程 Relay **排除**；本地 WSL 桥既不是公网 Relay，也不证明 SSH 远端工作区已支持。SSH 多宿主也不承诺进当前交付。 |
| C4 自研编辑器、多语言 LSP | [Zed：Agent Panel](https://zed.dev/docs/ai/agent-panel) · [Warp：Code](https://docs.warp.dev/code/overview/) | 自研 IDE/LSP **排除**；Diff 浏览、外部编辑器及经 Serena MCP 的能力分别核验，不能当同一件事。 |
| C5 数据持久与会话使用情况 | [Orca：Agents & Sessions](https://orca.dev/docs/model/agents-sessions) | **源码核对/部分**：本地事件和 Markdown 记忆，对话恢复、费用与历史指标需端到端验证；向量数据库个人记忆 **排除**。见 [工程约束](../AGENTS.md)。 |

## 下一轮排程

1. **P0：交付闭环的实机收口。** 只读 PR/CI、终端逐键输入、应用内快捷跳转和显式工作树基准分支均已落地（见上表 A4/A11/A13/B7），下一步是在隔离 Windows 环境验证其原生传输、ConPTY 与系统级键位，不重复实现。远端读权限（私有仓库）单独记账。
2. **P0：补测试证据。** 核对真实 Git 任务从启动、人工拒绝/批准、Diff、验收至提交的完整结果；Windows 壳/WSL/托盘只用受控隔离环境，无 CUA。没有设备、授权或二进制证据就保留未验。
3. **P1：补齐任务计划、按行审查反馈与历史验收证据的剩余段。** 本地计划草稿、行评论草稿与历史轮次读取已落地（A2/B2/B4）；剩余是自动规划/拆分、评论真正发送给 Agent 与完整证据画廊，先写明确的进出状态和故障用例。不要把显示文本伪装成完整闭环。
4. **P2：依照现有路线深化 SubAgent、Teams、Worktree 依赖与可视工作流。** 独立会话是基础，不提前改现有业务范围。移动/Relay、自研编辑器/LSP、向量记忆先不做。

维护规则：新增/更新一行时写清 **问题场景、直接证据、未验边界**；以集成提交和实际执行的脚本为准，不能只凭源码入口、绿色构建或产品 README 升级验收结论。真实外部测试记录环境或版本、用例名和结果；不要写账户信息。

## 历史批次进度（证据记录，结论已并入上表）

以下各批次为 2026-12-18 本地集成期间的时点记录，其中的测试计数与「本地/无头」结论只代表当时环境，不代表当前基线 `91e0e35` 的复跑结果；与上表不一致时以上表为准。

| 功能面 | 工作树证据 | 尚未覆盖 |
| --- | --- | --- |
| A4 应用内快捷跳转 | `196b9ae`；生产前端 Chromium 验了快捷键、选择结果、焦点恢复与输入法防抢。 | 不等于系统级快捷键、用户自定义键位或跨应用文件搜索。 |
| A11 任务终端输入 | `972865f`；Chromium 模拟 IPC 验了逐键、方向键、Ctrl+C、中文组合输入不重复、拒绝多行粘贴、读错误恢复及退出面板不杀任务终端。 | Windows 原生输入法、真实 ConPTY/PowerShell、颜色、完整滚屏与动态尺寸未验或未做。 |
| B7 公共 PR/CI | `2cb872f`；独立 Rust 假传输测试、Windows 目标模块编译、生产前端 Chromium 模拟 IPC 通过；打开面板未联系远端，用户明确点击才查询。 | Windows Tauri 中的系统 curl/真实 GitHub 未运行；未做私有仓库授权、GitLab、自动查询或远端写操作。 |
| B4 历史验收轮次与证据 | `87a99f1`；生产前端 Chromium 模拟 IPC 验了手选旧轮不被新轮替换、空产物零查询、真实缺失错误透出和旧请求晚到不串。跳过/取消不会显示通过。 | 只恢复历史定位与证据读取，不含完整图片画廊、缩略图/大文件传输或真实 Windows 产物生成。 |

### 本地集成验收（同日）

- **A2：部分补齐。** 手写任务目标、步骤和验收条件，审阅完整消息后只应用本地草稿；另行点击「开始会话」才调用创建和发送。取消不派发，失败保留计划，不等于自动规划、拆分或调度。
- **A13：已实现并验收。** 真实 Git 临时仓库验证不同基准、信任、错误引用、默认 HEAD，以及原分支和脏文件不变。当前 Linux 容器缺少原 supervisor 用到的 proc 项，测试用只转发 Git 的替身；不据此勾选生产 supervisor、Windows 或真实 WSL。
- **B2：部分补齐。** 工作树 Diff 的行内草稿能增删改及显式复制；按旧/新行、相对路径锚定，Diff 改变后停用旧锚点。不自动发送给 Agent、不写 GitHub PR 评论。
- **B4：本地无头已验。** 历史轮次隔离，空产物不查，缺件明确报错；以核心的 Base64 返回契约验了 UTF-8、真实 PNG/JPEG/GIF/BMP/WebP、损坏图和惰性 HTML。Windows WebView2 尚未执行。
- **B7：真实公共数据契约已核对。** 使用相同解析代码、Linux 测试传输读取 [Vela PR #25](https://github.com/jack-oliver-123/vela/pull/25)，按其 head 得到 5 个 check/status 记录；完整 Windows 应用的原生传输尚未实连。
- **整体验收**：48 项 Vitest、18 条生产前端 Chromium 交互、类型检查、生产构建、Rust 格式及仓库文档断链检查通过。GitHub Actions 未触发；真实外部 Agent、Windows ConPTY/系统键位与 WSL 等保留在未验栏。

### 任务依赖与团队角色计划

- **A8：规划层已实现。** 可写角色、依赖，草稿按环境和仓库保存；真实 Rust 从同一份计划稳定分层并拒绝环。角色是计划标签，不指定真实 Agent，也没有自动拆分、执行器或重启恢复。
- **A6：隔离 Windows 验收入口已备。** [五工作树无头脚本](acceptance/windows-worktree-orchestration.md) 明确要求隔离 runner。PowerShell 语法通过，Linux 构建识别测试为忽略；当前未运行 Windows，未勾生产调度前置。
- **本地验证**：51 项前端测试、4 项 Rust 图校验、19 条生产前端 Chromium 交互通过；最后一条通过测试接口驱动真实 Rust。类型检查与生产构建通过，未触发远端 CI。
- **A8 / A10：调度恢复仅限离线演练。** 在已校验计划中，可显式模拟首个就绪步骤中断；同一 Rust 模型写入隔离临时 SQLite 再重开，显示待对账、受阻依赖和仍可安排的步骤。不会创建任务、启动 Agent 或访问应用数据库；生产派发、真实任务恢复与 Windows WebView2 均未验。

### 本地恢复与工作树可见性验收

- **A8 / A10：** 真实 Rust/SQLite 演练用例从生产 React 的模拟 Tauri IPC 入口调用同一恢复实现。验证待对账、依赖阻塞、独立步骤保持可安排、失败重试，以及改稿/切换项目时丢弃晚到结果。该路径没有变更真实任务的 IPC。
- **B9：仅前置。** 在当前受管工作树的终端页查看和复制已分配端口；本地仅给回环候选，WSL 仅给数字。无头验了换任务不串、释放、断连和剪贴板失败，无监听探测或服务启动。未做嵌入式浏览器、监听验证、WSL 转发或实际 Windows 剪贴板验收。
- **A13：** 下拉说明明确工作树起点不改变交付目标；无头验证选入的本地 release ref 仍只传给创建任务 IPC，没有发交付命令。未变更既有集成、推送或草稿 PR/MR 的后端规则。
- **本轮统验：** 67 项 Vitest、TypeScript、生产构建、24 条 Chromium 147 生产页面交互（离线计划/恢复调用真实 Rust）、21 项 Rust Core 单测、格式和断链检查通过。单独的临时 Git 基准选择用例在仅转发真实 Git 的夹具中通过；实际 Linux supervisor 在当前容器初始化失败，不能将夹具记为原生验收。未触发远端 CI，未运行 Windows WebView2、隔离 Windows 多工作树、外部 Agent 或生产派发。

### 待审提示与现有审查区宽度

- **A5：** 可用任务快照中实际待审会话数超过 3 才出现柔性提示；展开和收起的收件箱入口都有描述。断连、读取失败不沿用旧数，没有新增请求、派发或审批限制。
- **C2：仅单个已有审查区。** 可用键盘和指针调整审查区，840px 窄窗仍保留会话，低于水平阈值上下堆叠。终端标签和输入节点在重排中保留，无额外开/关终端调用；没有多窗口或通用分屏。
- **统验：** 71 项 Vitest、TypeScript、生产构建、26 条 Chromium 147 无头交互通过；图规划及演练使用真实 Rust/SQLite 测试桥。独立 Windows WebView2、DPI、读屏软件和生产任务路径仍未验。

### 审查反馈进入当前输入

- **B2：本地消息草稿闭环。** 当前环境/任务/工作树内的有效行评论可预览并附到同一会话。非空草稿要求显式追加；改 Diff、源评论或目标草稿后旧预览不可应用。取消不写，撤销恢复原文，手改不被旧撤销覆盖。没有调用 Agent、任务调度或远程交付。
- **统验：** 73 项 Vitest、TypeScript、生产构建、27 条 Chromium 147 无头交互、Rust 格式和 298 条文档链接检查通过。Windows WebView2、真实 Agent 发送和 GitHub 评论仍未测试，也不属于该草稿入口。

### 当前项目的最近会话

- **A4：** 明确打开且成功加载消息的会话才计入当前窗口的最近记录。环境和项目独立；加载失败、删除或归档不显示旧记录。待处理和运行组保留优先，只在未筛选时按最近打开调整普通组，并且不自动启动会话。
- **最新本地统验：** 76 项 Vitest、TypeScript、生产构建、28 条 Chromium 147 无头交互（实际 React；计划/演练使用真实 Rust 与隔离 SQLite）、21 项 Rust Core 单测、格式及 298 条文档链接通过。真实 Windows WebView2、多工作树原生验收、真实外部 Agent、WSL 联调、窗口/托盘系统级行为仍未运行；生产自动派发未启用。

### 追问状态与队列恢复

- **A9：** 模拟真实 IPC 事件形状验证了明确点击排队后，状态依次为已排队、交接中、用户消息确认；取消会标出未发送的原消息和原因，送达未知不会当成成功或自动重发。迟到的旧会话结果不进入新会话。前端未新增或更改派发行为。
- **Rust 持久恢复：** 使用生产 SQLite schema 和同一个临时文件反复重开，直接验证 `queue::recover`：未交接项取消、交接未确认项标送达未知，已确认/已结算无新增记录；不同任务即使使用相同 queue ID 也各自隔离。没有运行真实 Agent、Core 原生启动或 Windows 进程交接。
- **本地统验：** 78 项 Vitest、TypeScript、生产构建、29 条 Chromium 无头交互、22 项 Rust Core 单测、格式和 298 条文档链接已通过。A9 浏览器步骤使用按核心真实事件形状写的 IPC fixture；真正 Windows/ACP 运行、重启和系统集成仍未验收。

### 工作树休眠与唤醒

- **A10：** 已实证旧版等待休眠 IPC 时仍允许第二次点击。修后生产 React 禁止重复操作，只以重新读取的核心快照切换状态，拒绝或读失败不会假报成功。重新读取不重发唤醒；切换会话后旧会话的失败提示不进入当前会话。
- **真实 Core + Git + SQLite：** Linux 临时仓库中休眠释放槽位并保留未提交文件，关闭重开后仍休眠；分支或项目配置变更会拒绝唤醒，恢复信任后分配独立槽位和端口、不发送 Prompt。测试只替代原生 supervisor 的 Git 调用传输，不证明 Windows Job Object、WebView2、系统托盘、WSL 或外部 Agent 的实机行为。
- **统验：** 旧版生产构建在新增断言上失败，修改后 30 条 Chromium 无头交互、78 项 Vitest、TypeScript、生产构建、22 项 Rust Core 单测、上述 Linux 生命周期用例、Rust 格式和 298 条文档链接均通过。没有推送或触发远端 CI。

### 检查点与本地提交

- **B3 前端：** 旧版刷新 Diff 后仍可点旧预览的「提交」，新增生产 Chromium 用例基线复现。修后刷新即撤销旧预览；回退需明确确认，取消时没有回退 IPC，提交只能发送当前任务的新预览，旧任务回包不串。该用例使用替身 IPC，不执行 Git 操作。
- **B3 核心：** 临时真实 Git 仓库复现并修复受管工作树脱离原分支仍可回退、已跟踪文件被后来 ignore 漏入快照、历史路径覆盖当前 ignored 文件、有效提交后索引因工作文件被误判而报错。回退前拒绝同路径/父子 ignored 冲突，不移动现有回退目标；执行前保存可备份改动，普通未跟踪文件可从自动备份恢复。拒绝了过期提交预览；Git 索引合并保留不冲突的暂存内容，遇冲突拒绝且不覆盖内容。
- **本地验收边界：** 78 Vitest、TypeScript、生产构建、31 条 Chromium 无头交互、23 项 Rust Core 单测、5 项 B3 临时 Git 和既有 A10/base 两项回归通过。Git 用例的 supervisor 仅替换为本地 Git 转发，不代表 Windows Job Object 或 WebView2 实机；Windows 路径大小写行为和任意外部并发场景未在本轮验证。没有触发远端 CI、发版或接触真实项目文件。

### 本地集成预检

- **B8：只读入口。** 显式检查当前任务与主工作区检出的目标分支，显示工作树状态、目标未包含的提交和 build/test 配置。源/目标 SHA 不同但目标已收录任务提交时不显示有独立提交；未信任、读错、过滤器/Git 链接未知和过时结果都不报就绪。没有输出原始配置或执行授权。
- **边界与证据：** 32 条生产 React Chromium 无头交互（B8 为 IPC 替身）、80 Vitest、类型检查及生产构建、23 Rust Core 单测、9 项临时真实 Git 集成（含 B8 两项）通过。实际 Linux Git fixture 验了读取不改 refs、索引内容及时间戳、工作树、状态或事件，不启动 build/test；没有执行审批、rebase、远端操作或生产派发。当前 Windows WebView2、真实 ACP 和五工作树原生验收仍待隔离 runner。


### 对齐目标与隔离 Windows ACP 准备

- 以[本地 ADE 对齐目标](acceptance/ade-alignment-goal.md)和本账本跟踪可验收核心能力，不把本地无头证据、旧版 CI 或竞品全部功能混作完成。当前新增的[隔离 Windows ACP 入口](acceptance/windows-live-acp.md)默认只检查操作系统、已安装工具与显式适配器的文件元数据/SHA-256，不启动适配器或 probe。
- 官方 PowerShell 7 在 Linux 成功解析；五个拒跑场景均非零退出，假适配器与工具哨兵未执行。Rust 验证平台/授权/哈希护栏；真实用例仍为 ignored，没有启动 adapter、网络模型或 Windows 测试。五工作树沿用既有隔离脚本，原生证据门槛不变。
