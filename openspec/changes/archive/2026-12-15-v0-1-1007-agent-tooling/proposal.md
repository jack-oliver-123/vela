## Why

Vela 目前只是 MCP **客户端**（`openspec/specs/mcp-client/`），外部 AI 无法读取或驱动它：任务列表、事件游标、Diff、验收证据都只能由人在界面里看。v0.1.1006 刚把 `evidence.index` 元数据接口与归一化事件投影落到 `crates/vela-core`，这些正是外部工具面需要的只读真相源；趁该上下文仍热，把它包成一层本机 stdio MCP Server 的成本最低。

本 change 是**轨道 A1（外部 AI MCP）**，排在轨道 I（内置自研内核的 Vela 工具）之后。用户主需求是「内置 chat 能操作 Vela 自身功能」，由轨道 I 承担；本 change 服务于外部 AI 经 stdio 驱动 Vela，两者不互相替代。

本 change 只捕获 `docs/roadmap/v0.1.1007.md` 中的**外部只读工具面这一段**。该版另外三条轨道（内置内核工具 I、受审批约束的写入工具 A2/A3、多 Worktree DAG 编排 B）不在本 change 范围内，理由见「未覆盖 / 未核验」。

## What Changes

- 新增 `vela-mcp` stdio MCP Server 二进制，**默认关闭、由用户在设置面板显式启用**，不监听 TCP、不做远程 Relay；**不复用** `crates/vela-core/src/bridge.rs` 的 HMAC loopback 通道先例。
- **左下角设置入口**：把现有 34px 状态行（`ui.rs:1503-1519`）整行改为可点击入口，打开设置面板；版本与连接状态移入面板顶部。面板提供「安装工具面 / 生成 Skill」开关与状态展示。
- 暴露 6 个只读工具：`tasks_list` / `task_get` / `events_query` / `diff_get` / `verify_evidence` / `approvals_list`。返回值只来自 `events.seq` 归一化事件与真实 Git Worktree，**不暴露 ACP v1/v2 原始报文**。
- 打通 `audit_logs` 的写入路径：该表在 `packages/velad/sql/001_init.sql` 已存在，但当前全仓无任何写入代码。每次工具调用记录调用方、工具名、目标与耗时。
- 新增 `SKILL.md` 生成：真相源写入 `~/.vela/skills/vela/`，头部记录版本、来源与信任状态；右侧 Agents 若要使用须自行安装，Vela 不自动推送。**不联网下载**——工具是 `cargo build` 产物随发布包分发，Skill 由本地工具清单生成。
- 新增 `skill.synced` 归一化事件，供界面与审计追溯同步结果。

### 已定的界面与配置口径（2026-12-14 访谈）

| 决策 | 结论 | 理由 |
| :--- | :--- | :--- |
| 「下载」语义 | **本地释放 / 生成**，非联网下载 | 无远端来源；SKILL 内容须与本地工具清单一致 |
| 左下角形态 | 整行可点击，打开设置面板；版本与连接状态移入面板 | `DESIGN.md` 禁止侧栏塞密集按钮 |
| 启用状态真相源 | **文件存在性**（`vela-mcp.exe` 与 `~/.vela/skills/vela/SKILL.md` 是否在位） | 零 schema 变更、零新配置格式 |
| 设置面板归属 | **先不建 change**，等 A1 工具名与清单定稿 | 面板要列工具名，而名字未定 |
| 工具名形态 | **全下划线**：`tasks_list` / `task_get` / `events_query` / `diff_get` / `verify_evidence` / `approvals_list` | 主流客户端只收 `^[a-zA-Z0-9_-]{1,64}$`，点号注册失败 |
| SKILL 内容口径 | **只列 6 个只读工具**，不提未开放的写入工具 | 不诱导外部 Agent 探测不存在的能力 |
| `events_query` 分页 | `limit` 默认 200 / 上限 500，返回 `nextCursor` | 事件流可能数千条，无上限会塞爆调用方上下文 |
| `approvals_list` 语义 | **只列真正待审**（有 request 无 decision），不返回已决/超时项 | 工具名即语义，混入已决项会污染 |
| 面板失败态 | 三种情况分别一行文案，不合并成「部分失败」 | `DESIGN.md` 禁止弹层堆解释文字 |

**零 schema 变更**：本 change 不新增表、不新增列、不改 `tasks` 状态机、不改槽位分配与审批队列。`audit_logs` 复用既有表。

**不持有 `Core`**：`vela-mcp` 以 SQLite 只读连接读取，不调 `Core::open`。实测确认 `native.lock` 为独占锁，GUI 在跑时第二个 `Core::open` 必然失败；复用仓库已有先例 `Core::doctor_report` 的 `SQLITE_OPEN_READ_ONLY` 路径。

**不在本 change 范围**：左下角设置面板的 UI 实现（新建独立 change，等工具清单定稿）。本 change 只交付工具面二进制、Skill 生成与审计，以及供 UI 后续消费的状态字段。

## Capabilities

### New Capabilities

- `agent-tool-surface`：本机 stdio MCP Server 的只读工具面——工具清单、默认关闭的开启方式、只读边界（只返回归一化事件与真实 Git 数据）、调用审计。
- `skill-distribution`：内置 `SKILL.md` 在 `~/.vela/skills/` 的生成、版本 / 来源 / 信任状态记录，以及由用户自行安装到外部 Agent 的机制。

### Modified Capabilities

无。`mcp-client` 描述的是 MCP 客户端行为，本 change 新增的是服务端，不改变既有客户端需求。

## Impact

- `crates/vela-core/src/bin/`：新增 stdio server 入口（现有仅 `vela-wsl.rs`）。
- `crates/vela-core/src/lib.rs`：为只读查询补审计写入；不改既有公开方法签名。
- `crates/vela-core/src/mcp.rs`：现有文件是客户端实现（`spawn` / `probe` / `call`），服务端需与其明确分文件，避免混淆两种方向。
- **不新增 `Core` 公开方法**：原计划新增 `Core::approvals()`，改为从 `events` 推导（见 design D3），因此对 `vela-core` 的公开 API 零增量。
- `~/.vela/skills/vela/`：内置 Skill 真相源，当前不存在，为新建目录。
- **不创建** `.agents/skills/vela/` 与 `.claude/skills/vela/`——右侧 Agents 的安装由用户自行完成，不属本 change。
- 信任判定复用 `repositories.trusted_config_hash`（`lib.rs:1067`、`workspace.rs:102`），不新建信任表。
- 打包：发布包仍不含 Node、WebView2、Chromium；新增二进制须一并纳入 `cargo build` 与依赖检查。

## 未覆盖 / 未核验

**本 change 明确不做的事：**

- `prompt_send`（写入工具）未纳入。它引入「派发」，会触碰状态机与审批队列。
- `approval_decide` / `commit_create` 未纳入。`approval_decide` 存在自审批环路：外部 Agent 可经同一条 stdio 通道批准自己触发的 `Ask`，而 `Core::decide(request, choice)` 目前**没有调用方身份参数**（`Approval` 结构体只有 `session: bool`）。L3 全局 `Deny` 仍由 `operator_policies` 硬拦截，但 `Ask` 档会被绕过。该轨道的前置条件是先补调用方身份，未补前不上。
- 多 Worktree DAG 编排未纳入。其候选验收依赖 v0.1.1004 的「3–5 个受管 Worktree 并发实机验收」，该项至今未勾；在未验证的并发底座上叠加依赖图会让故障不可归因，且 DAG 是 v0.1.1010 图编排的唯一底座，返工代价最高。
- `specs/` 与 `tasks.md` 已补齐并通过 `openspec validate`。
- 已实现 `vela-mcp` stdio 二进制、只读查询模块、审计写入与内置 Skill 生成。

**已知技术风险（已实测或待核验）：**

- `native.lock` 独占锁已实测确认，`vela-mcp` 已改为只读连接（见 design D2）。
- `permission.decision` 的五个写入点已验证可配对 `reqId`；`approvals_list` 复用 `pending_requests` 查询，排除已决与超时项。

**已验证项：**

- 真实 `vela-mcp.exe` stdio 子进程完成 `initialize` + `tools/list`，不兼容协议版本返回明确错误。
- 桌面核心持有 `native.lock` 时，只读 SQLite 连接仍能查询任务与事件。
- 6 个只读工具、事件分页、Diff 256 KiB 截断、证据授权校验、待审项过滤、审计占位与审计失败阻止返回数据，均由单测覆盖。
- 内置 Skill 生成头部、覆盖保护与双外部目录不写入已由单测覆盖。

**仍未验证项：**

- 没有用真实外部 MCP 客户端（Claude / ChatGPT 等）完整跑「列任务 → 看事件 → 取 Diff → 取证据」端到端验收。
- 未在桌面 UI 中接左下角设置面板（属于后续 change）。
