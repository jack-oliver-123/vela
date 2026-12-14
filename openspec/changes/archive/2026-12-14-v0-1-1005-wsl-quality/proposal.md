## Why

Windows 侧的进程树回收与路径约束解决了宿主问题，但真实项目常跑在 WSL2 的 Linux 原生文件系统里；`/mnt/c` 上的 I/O 与权限语义会让 Git、Worktree 与验收失真。同时验收失败后缺少自动回喂、证据缺少统一入口、远程交付与个人记忆仍靠手工。

## What Changes

- 新增 WSL 原生核心：`crates/vela-core` 构建为 Linux 可执行核心，在发行版原生文件系统中管理仓库、Worktree、Job/进程组、SQLite 与事件。
- 新增跨环境连接：Windows 客户端通过带一次性授权的 loopback 或命名管道连接 Linux 核心，令牌只存内存，禁止进入 URL、日志与持久存储。
- 新增环境切换器：显示 Windows / WSL 与发行版，切换后任务列表、执行环境、端口与审批状态保持一致；`/mnt/c`、UNC 与符号链接绕行一律拒绝。
- 新增 Verify 自愈循环：失败摘要可点击回喂当前 Agent，最多复验一次；每轮保留原始日志、退出码与重试原因。
- 新增 `.vela/hooks/` 确定性事件钩子（`PreTaskExec` / `PostTaskExec`），执行前必须通过仓库配置信任与策略审批。
- 新增原生证据画布：挂载 `${VELA_ARTIFACTS_DIR}` 的截图、Console 摘要、测试报告与日志，按任务/轮次浏览，缺失显示空态。
- 新增交付闭环：任务外只读预审、合并前临时集成区语义冲突检查、Push 与草稿 PR/MR（失败保留本地分支与重试入口）。
- 新增 Markdown-first 记忆与账本：个人/项目记忆、会话开关、`Today`、Token 与已知费用账本、深浅色主题与快捷键。

## Capabilities

### New Capabilities

- `wsl-core-bridge`: WSL2 Linux 核心、一次性授权连接与环境隔离
- `task-hooks`: 确定性事件钩子与信任/审批约束
- `evidence-canvas`: 证据型产物挂载与浏览
- `delivery-review`: 只读预审、临时集成区冲突检查与远程交付
- `memory-and-cost`: Markdown 记忆、`Today` 与成本账本

### Modified Capabilities

- `verification`: 新增失败摘要回喂自愈、`when` 路径筛选增强与证据目录
- `environment-doctor`: 新增 WSL 连通性、发行版、核心版本与 Linux 依赖检查

## Impact

- 改动：`crates/vela-core`（Linux 构建、bridge、delivery、evidence、personal）、`apps/native`（环境切换器、证据画布、`Today`、主题与快捷键）、`vela-native.exe doctor`。
- 数据：WSL 数据位于该发行版 `~/.vela`；`VELA_WSL_HOME`、`VELA_WSL_CORE` 可覆盖路径。
- 未覆盖：真实 Linux ACP 与模型、真实 GitHub/GitLab 远端 PR/MR 与凭据链、WSL 交互终端（ConPTY 仅 Windows）、Markdown/Mermaid/Spec 图表渲染。
