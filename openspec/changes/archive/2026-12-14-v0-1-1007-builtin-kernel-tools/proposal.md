## Why

内置自研内核（`vela-builtin` / `KernelWork`）的 chat 现在只能读写**任务工作区里的文件**——`kernel::tools()` 只有 `read_file` / `glob` / `grep` / `write_file` 四个工具（`kernel.rs:55-79`）。用户说「让 chat 直接操作我们产品内部的功能」时，模型无法建任务、发指令、查事件、看 Diff、看审批、提交，只能绕回 GUI 手动点。

`KernelWork` 已经在 `kernel.rs:371` 持有 `Arc<Core>`，`Turn` 结构体也持有 `core`（`kernel.rs:373` 的 `begin` 把它传进线程）。所以这批工具不需要 MCP、不需要 stdio、不需要新的进程边界——只要在 `Turn::tool` 的分发里加分支，直调 `Core` 的既有公开方法。

本 change 是 `docs/roadmap/v0.1.1007.md` 的**轨道 I**，排在所有对外 MCP 轨道（A1/A2/A3）之前。

## What Changes

- 在 `crates/vela-core/src/kernel.rs` 的 `tools()` 里新增 6 个「操作 Vela 自身」的工具，与现有 4 个文件工具并列。
- 在 `Turn::tool` 的分发 `match` 里新增对应分支，直调 `Core` 既有公开方法，不新增 `Core` API。
- 工具输出统一走既有 `tool.call` / `tool.result` 事件（`kernel.rs:617-636`），界面无需新渲染路径。
- **不做工具层审批门禁**：新工具不调 `request_approval`，直接执行。

**零 schema 变更**：不新增表、不新增列。

**零状态机变更**：不改 `tasks` 状态机、不改槽位分配、不改 `operator_policies` / `session_grants`。

**保留的地基（不可省）**：`Core::decide` 内部对 L3 全局 `Deny` 的每次重查（`lib.rs:1325-1333`）、`operator_policies` 与 `session_grants` 物理分表、`Ask` / `Deny` 必须透传规则名与原因。这些不是「权限功能」，是 `AGENTS.md §3` 的硬底线，与工具层是否接审批无关。

### 工具范围（首版）

| 工具 | 直调的 `Core` 方法 | 位置 |
| :--- | :--- | :--- |
| `vela_tasks` | `Core::tasks()` | `lib.rs:1543` |
| `vela_task` | `Core::task(key)` | `lib.rs:1586` |
| `vela_events` | 与 `Core::events` 共用按 `seq` 读取的 SQL，在查询时限制行数 | `Core::event_page` |
| `vela_diff` | `Core::diff(task)`，256 KiB 截断 | `lib.rs:1538` |
| `vela_approvals` | 与重启恢复共用按任务、请求 ID 和事件顺序匹配的 EXCEPT 查询 | `pending_requests` |
| `vela_create` | `Core::create_with_engine(...)` | `lib.rs:1615` |

**同任务限制**

实测中，运行中的内核任务拒绝向自己再次派发消息，也拒绝提交自己的工作树。检查针对目标任务，其他空闲任务的操作需要另行评估。首版不注册 `vela_prompt` 或 `vela_commit`。

**明确不做**：

- `trust` / `set_policy` / `add_engine` / `add_mcp` / `register`——让模型改自己的安全闸门等于拆掉闸门。
- 终端交互（`terminal_open` / `write` / `resize`）——ConPTY 按键映射代价远超收益。
- `archive` / `sleep` / `wake`——资源生命周期应由人决定。
- **Skill 对外分发**——左侧 Harness 的内置 Skill 放 `~/.vela/skills/`，不自动装到右侧 Agents。其他 Agent 要用须自行安装。

### 已定口径（2026-12-14 访谈）

| 决策 | 结论 | 理由 |
| :--- | :--- | :--- |
| 轨道定位 | 内置先做，外部 MCP 后做 | 内置是主需求，且不需要 stdio / `rmcp` / SKILL / 设置面板 |
| 权限首版 | **不做工具层门禁**，直调 `Core` | 用户明确「先不做权限功能后续补」 |
| 保留地基 | `Core::decide` 的 L3 重查、分表、规则名透传全保留 | 是 `AGENTS.md §3` 红线，不是可选功能 |
| 工具命名 | `vela_` 前缀 + 下划线 | 与既有 `read_file` / `write_file` 风格一致 |
| 内置 Skill 位置 | `~/.vela/skills/`，随产品分发、可校验、可升级 | 左侧 Harness 自有真相源 |
| 其他 Agent 用 Skill | **必须先自行安装**，Vela 不自动推送到 `.agents/` / `.claude/` | 左侧能力不无声扩散到右侧 |
| 建任务数 | **不限制**，AI 判断或用户指定 | 用户明确指令 |

## Capabilities

### New Capabilities

- `builtin-kernel-tools`：内置自研内核的 Vela 自身操作工具——工具清单、直调 `Core` 的边界、明确不开放的高危动作、事件留痕。

### Modified Capabilities

- `agent-kernel`：内核的工具集从「仅工作区文件」扩展到「工作区文件 + Vela 自身操作」。这是既有能力的**行为扩展**，需 delta spec 记录新增工具与边界。

## Impact

- `crates/vela-core/src/kernel.rs` 注册并分发六个工具，`kernel/tests.rs` 覆盖工具行为。
- `crates/vela-core/src/lib.rs` 提取私有事件分页与待审查询，补充引擎准入错误详情和运行中任务回归测试。公开接口保持不变。
- `apps/native/src/ui.rs`：**零改动**——工具调用走既有 `tool.call` / `tool.result` 事件，界面已有无边框内联折叠渲染。
- 无新依赖：不需要 `rmcp`、不需要 `tokio` 新 feature。

## 未覆盖 / 未核验

**本 change 明确不做的事：**

- 新工具的独立审批门禁延后。`vela_create` 可直接在已信任仓库创建工作树，沿用引擎准入、仓库信任和资源校验。`Core::decide` 的策略重查只发生在审批路径，不能代替建任务门禁。
- 外部 AI 的 stdio MCP 工具面不在本 change（轨道 A1，已建 `v0-1-1007-agent-tooling`，后做）。
- `SKILL.md` 生成与同步不在本 change。
- 左下角设置面板不在本 change。
- DAG 编排不在本 change（轨道 B）。

**验证范围**

- Windows 自动化覆盖运行中同任务的拒绝路径、未验证引擎拒绝、六个工具的调用和事件记录。临时 JSONL 模型在同一轮创建了 9 个真实 Git 工作树，子任务均未自动收到指令。
- 尚未用真实模型或桌面界面验收。
