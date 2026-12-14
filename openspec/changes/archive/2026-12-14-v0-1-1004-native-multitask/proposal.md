## Why

原生壳已能跑通单任务，但真实工作是多任务并行：一边等验收、一边改代码、一边看历史。同时外部 ACP 只是唯一引擎，缺少自研内核与 MCP 工具链，无法覆盖「同一界面切换引擎」与「按仓库启用工具」的日常需求。

## What Changes

- 新增多任务编排：3–5 个受管 Worktree 并发，每任务独立 Job Object、端口槽位、事件游标、审批队列与检查点；Mission Control 总览。
- 新增任务休眠/唤醒与槽位复用：休眠保留分支与历史，唤醒前校验 Worktree、端口与配置信任状态。
- 新增专注态交互终端抽屉，与只读 Shell 输出分离，终端子进程仍走 Job Object。
- 新增自研 Vela 内核最小闭环：稳定前缀、固定工具 Schema、仓库 `AGENTS.md`、动态消息追加，受控 `read_file` / `glob` / `grep`。
- 新增统一 MCP Client：Serena 与 Playwright 预置模板，按仓库启用并纳入同一审批与会话授权。
- 新增 FIFO 追问队列与跨引擎切换：追问交接中断时显示「送达未知」，不自动重发。
- 扩展 `doctor`：检查 ACP 适配器版本与摘要、登录态、MCP 运行时、PATH 与 Job 能力。

## Capabilities

### New Capabilities

- `multi-task-orchestration`: 并发任务、Mission Control、休眠唤醒与槽位复用
- `interactive-terminal`: 专注态交互终端与 Job Object 约束
- `agent-kernel`: 自研内核的上下文组装与受控本地工具
- `mcp-client`: 统一 MCP 客户端与预置模板

### Modified Capabilities

- `event-stream`: 新增多任务独立同步、读取失败保留投影与退避重试、审批提醒去重
- `repository-workspace`: 新增休眠/唤醒、槽位复用与归档对账
- `acp-agent-integration`: 新增引擎切换与原生恢复/历史回退分离

## Impact

- 改动：`crates/vela-core`（编排、队列、MCP、内核）、`apps/native`（Mission Control、终端抽屉、多任务同步）。
- 依赖：`packages/vela-agent` 从占位变为最小内核实现；MCP 运行时（Serena、Playwright）按仓库启用。
- 未覆盖：系统托盘/Toast/全局热键/任务栏角标；第二真实 ACP 适配器验收；多档 DPI、系统重启与长时性能。
