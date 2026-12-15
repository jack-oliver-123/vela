## Context

Vela 的 MCP 方向目前是单向的：`crates/vela-core/src/mcp.rs` 是**客户端**（`spawn` / `probe` / `call`，342 行），`openspec/specs/mcp-client/` 也只描述客户端。外部 AI 无法读取 Vela 的任务、事件、Diff 与证据。

同时 `crates/vela-core` 已经具备服务端所需的全部只读真相源：

| 工具需要的 | 现有实现 | 位置 |
| --- | --- | --- |
| `tasks_list` / `task_get` | `Core::tasks()` / `Core::task(key)` | `lib.rs:1543` / `lib.rs:1586` |
| `events_query` | `Core::events(task, cursor)`，按 `seq` 升序 | `lib.rs:1593` |
| `diff_get` | `Core::diff(task)` → `workspace::diff`（真实 Git） | `lib.rs:1538` |
| `verify_evidence` | `Core::evidence_index(task, run, step)` | `evidence.rs:82` |
| `approvals_list` | **无公开访问器**，`Pending` 是私有结构，只在 `Core` 内部 `active` map 中 | `lib.rs:156-169` |
| 审计 | `audit_logs` 表已建（`001_init.sql:117`，`task_id` / `session_id` 均 **无外键约束**），**全仓零写入代码** | 待补 |

**已实测的硬约束（本 change 最关键的事实）**：`Core::open` 在 `lib.rs:231-237` 对 `native.lock` 调 `try_lock()`，失败即返回错误「Vela 已在运行，请从托盘恢复」。用 `rustc` 编译探针实测确认：Windows 上该锁为**独占、跨进程、非阻塞**（第二个持有者拿到 `WouldBlock`，同进程第二次 `try_lock` 同样失败）。

推论：`vela-mcp` **不能**像 `bridge::serve`（`vela-wsl`）那样调 `Core::open`。Windows 上唯一的 `Core` 实例由 `apps/native/src/ui.rs:536` 的 `bridge::connect` 以 `Endpoint::Local` 持有；只要 GUI 在跑，任何第二个 `Core::open` 必然硬失败。

约束：

- `openspec/config.yaml` 的 12 条红线（UTF-8 stdio、Job Object、`events.seq` 唯一真相源、`operator_policies` / `session_grants` 分表、复用优先等）。
- 本 change 只做 A1（只读面），零 schema 变更、零状态机变更。
- `bridge.rs` 已有一条 HMAC + TCP loopback 通道（`Channel::new` 强制 `ip().is_loopback()`），那是 WSL 专用。MCP Server **不得**复用它作为「本机就是安全的」的理由。

## Goals / Non-Goals

**Goals:**

- 让外部 AI 经本机 stdio 完成「列任务 → 看事件 → 取 Diff → 取证据」闭环，全程无网络监听。
- 所有返回值只来自 `events.seq` 归一化事件与真实 Git Worktree，不暴露 ACP 原始报文。
- 每次工具调用可审计，可追溯到调用方、工具名与结果。
- `SKILL.md` 可从两个约定目录回读版本、来源与信任状态。
- **与 GUI 共存**：工具面在 `Vela.exe` 运行时不因 `native.lock` 而失效。

**Non-Goals:**

- 不做写入工具（`prompt_send` / `approval_decide` / `commit_create`），理由见 proposal「未覆盖 / 未核验」。
- 不做内置自研内核的工具扩展——那是轨道 I，进程内直调 `Core`，与本 change 的 stdio 路径无关。
- 不做远程 Relay、不做 TCP 监听、不做鉴权令牌体系（stdio 继承调用方进程身份）。
- 不改 `tasks` 状态机、不改槽位分配、不改审批队列语义。
- 不新增数据库表或列。
- 不实现外部来源 SKILL 的安装与独立信任模型。

## Decisions

### D1：用官方 `rmcp` SDK，不自写 JSON-RPC 帧

`rmcp` = 官方 Rust SDK（`modelcontextprotocol/rust-sdk`，4224 星，Apache-2.0，crates.io 64.6M 下载，`max_version 3.13.0`，`rust_version 1.88`）。本机 `rustc 1.97.0` 满足。`tokio` 已在 `crates/vela-core/Cargo.toml` 的依赖里（虽目前只用到 `sync::oneshot`），不需新引入异步运行时。

替代方案与不采用原因：

- **手写 JSON-RPC**（照抄 `acp.rs:162` 的 `request` / `read` 模式）：`acp.rs` 已有可复用帧代码，看起来成本最低。但它要自己实现 `initialize` 能力协商、`tools/list` schema 校验、`notifications/cancelled`、协议版本拒绝等边界，而这些正是 SDK 唯一的价值所在。手写意味着 Vela 要长期跟踪 MCP 协议演进，与「复用优先」红线冲突。
- **`fastmcp_rust`**（`Dicklesworthstone/fastmcp_rust`，43 星，NOASSERTION 许可证，2026-12 仍活跃）：star 数与下载量远低于官方 SDK，且许可证为 `NOASSERTION`——红线要求核验许可证，此处无法给出确定的 SPDX 标识。
- **`rmcp` fork `4t145/rmcp`**（72 星，Apache-2.0，最后推送 2025-03）：已停滞近 20 个月，不可固定到受维护的 SHA。

`rmcp` 的许可证注意点：仓库 `LICENSE` 说明项目正从 MIT 迁移到 Apache-2.0，crates.io 元数据为 Apache-2.0。对 Vela（`publish = false`，内部使用）无冲突，但需在 `Cargo.toml` 固定到具体版本而非浮动范围，避免协议行为漂移。

### D2：独立二进制 `vela-mcp`，默认关闭，**不持有 `Core`**

新增 `crates/vela-core/src/bin/vela-mcp.rs`，与 `vela-wsl.rs`（WSL 核心）并列。命名沿用 `vela-native.exe` / `vela-wsl` 的既有模式。

- **默认关闭**：不在 `Vela.exe` 启动链里自动拉起；只能由外部 Agent 显式配置 command 启动。
- **不放进 `apps/native`**：GPUI 界面进程与工具面解耦。
- **不放进 `packages/worktree-win`**：该包收敛平台脏活，与工具面无关。

**进程模型（修正原方案）**：原计划让每个 `vela-mcp` 进程各自 `Core::open(home)`。实测证明不可行——`native.lock` 是独占锁，GUI 在跑时 `Core::open` 必然失败。

改为**只读数据库直连**，复用仓库已有的成熟先例 `Core::doctor_report`（`lib.rs:820-828`）：

```rust
Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?
```

`doctor_report` 已证明这条路在 Vela 自己的数据目录上可用，且不需要 `native.lock`。SQLite 已是 WAL + `busy_timeout=5000`（`001_init.sql:1-4`），读不阻塞 GUI 的写。

替代方案与不采用原因：

- **经 `bridge.rs` 的 loopback 通道转发到 GUI 进程**：`dispatch` 已有 30+ 操作的成熟命令面，看起来最省事。不采用——roadmap 明写「不监听 TCP」，且 `bridge` 是 WSL 专用 HMAC 通道，复用会让「本机」被当作「可监听」的理由。
- **让 GUI 进程内置 stdio MCP**：不采用——GUI 崩溃即工具面不可用，且 stdio 会与 GPUI 的事件循环争抢 stdin。
- **`Core::open` + 失败时降级**：不采用——两套路径两套语义，只读工具的行为会随 GUI 是否在跑而变。

### D3：`approvals_list` 从 `events` 推导，不新增 `Core` 方法

原方案（新增 `Core::approvals()` 读 `active` map）在只读模型下**不可行**：`active` 是 `Core` 的内存字段，而 `vela-mcp` 不持有 `Core`。

改为从数据库推导：`permission.request` 事件减去已有对应 `permission.decision` 的条目，按 `reqId` 配对。

- 这比原方案**更符合** `AGENTS.md` 红线「前端与核心只能消费 `events.seq` 归一化事件」——`active` map 是内存投影，`events` 才是真相源。
- 顺带解决了「GUI 重启后内存态丢失」的问题：事件在库里，审批历史不丢。
- 事件已含 `reqId` / `riskLevel` / `ruleName` / `target` / `reason` / `allowSessionOption` / `options`（`lib.rs:1285`），字段足够，不需新事件。

已知局限：**已核验解决**。`permission.decision` 的五个写入点全部带可配对的 `reqId`：

| 行号 | 场景 | `reqId` 来源 |
| --- | --- | --- |
| `lib.rs:286` | 进程中断超时置 deny | 同一条 EXCEPT 查询的结果 |
| `lib.rs:1145` | 用户主动停止 | `pending.info.request` |
| `lib.rs:1270` | `session_grant` 放行 | `request` |
| `lib.rs:1350` | 用户审批 | `request` |
| `lib.rs:1980` | `operator_policy` 拦截 | `request` |

而且 `lib.rs:281` 已经写了**完全现成的待审查询**（用于重启恢复时把悬挂审批置为超时 deny）：

```sql
SELECT json_extract(payload_json,'$.reqId') FROM events WHERE task_id=?1 AND kind='permission.request'
EXCEPT
SELECT json_extract(payload_json,'$.reqId') FROM events WHERE task_id=?1 AND kind='permission.decision'
```

`approvals_list` 直接复用这条 SQL，不重写语义。这是本 change 最划算的复用：待审判定逻辑已经在生产代码里跑过（重启恢复路径），不是新发明的。

### D4：审计写入点集中在分发层，不进 `Core` 各方法

在 `vela-mcp` 的分发层（`tools/call` 处理处）统一写 `audit_logs`，而不是在 `Core::tasks` / `Core::diff` 等方法里各写一份。

- 理由：审计语义是「外部工具调用」，不是「Core 方法被调用」。界面自己调用 `Core::tasks` 不该产生 `audit_logs` 记录。放在分发层让「谁触发的」自然成立。
- `audit_logs` 表列：`task_id` / `session_id` / `action_type` / `command_or_target` / `policy_decision` / `exit_code` / `duration_ms` / `created_at`。只读工具没有 `task_id` 时（如 `tasks_list`）需一个显式占位值，不能留空字符串假装有任务。
- `policy_decision` 列无 CHECK 约束（`001_init.sql:125`），只读工具写 `read_only` 而非伪造 `Allow`——避免审计日志里出现「工具面自封的允许」，与 `operator_policies` 的真相源混淆。

替代方案：只在有 `task_id` 的调用写审计。不采用——`tasks_list` 与 `approvals_list` 是最需要留痕的（它们暴露全局面貌），漏掉会让审计有洞。

### D5：`SKILL.md` 真相源放 `~/.vela/skills/`，不自动推送到外部 Agent

2026-12-14 用户决策修正了原方案：内置 Skill 的真相源放 `~/.vela/skills/`（随产品分发、可校验、可升级），右侧 Agents 若要使用须**自行安装**到 `.agents/skills/` 或 `.claude/skills/`；Vela **不自动推送**。

这保证了左侧 Harness 的能力不会无声扩散到右侧——`AGENTS.md §3` 的「未信任仓库冻结第三方 SKILL.md」语义也才成立。

`~/.vela/skills/` 当前不存在（实测），是新建目录。头部写三项：`version`（`crate::VERSION`）、`source`（`generated`）、`trust`（产品内置 = trusted）。

替代方案与不采用原因：

- **自动生成到 `.agents/skills/vela/` 与 `.claude/skills/vela/`**：原方案。不采用——这等于 Vela 替用户决定右侧 Agent 该有什么能力，且会与用户自己装的同名 Skill 冲突。
- **新建 `skill_packages` 表**：不采用——本 change 零 schema 变更；版本与来源写进文件头即可回读。
- **写入仓库内 `.vela/`**：不采用——该目录在历史 PRD 里是「轻量 Spec」语义（`docs/archive/legacy/prd/vela-v0.1.1001-prd.md:107`），混写会撞车。

代价：用户需手动安装 Skill 到外部 Agent 才能用；左下角设置面板只提供「启用工具面 / 安装 Skill」入口，不提供自动导出。

### D6：`vela-mcp` 只读边界靠「不注册写工具」而非「运行时拒绝」

`tools/list` 只返回 6 个只读工具；`tools/call` 对未注册名字返回标准 MCP 错误。不实现「注册了但运行时拒绝写」的模式。

理由：不存在的工具无法被调用，比「存在但会拒绝」少一个攻击面，也让 `SKILL.md` 的工具清单与代码天然一致（都是同一份常量）。

### D7：工具名全下划线，不用点号

roadmap 原文写的是点号形态（`tasks.list` 等）。官方 MCP schema 的 `Tool.name` 只是 `string`，无字符约束；但 Claude / OpenAI 等主流客户端实际只接受 `^[a-zA-Z0-9_-]{1,64}$`。点号会导致工具注册直接失败——硬故障，无兼容余地。

定为：`tasks_list` / `task_get` / `events_query` / `diff_get` / `verify_evidence` / `approvals_list`。

替代方案：文档保留点号、MCP 层转下划线。不采用——这会造成「SKILL.md 写的名字调不通」这种最难定位的问题。代价是 roadmap / proposal / design 里的点号写法已全部改写。

## Risks / Trade-offs

- **`events` 与 `tasks` 的只读查询需自己拼 SQL，绕开了 `Core` 的既有实现** → 缓解：`Core::tasks()`（`lib.rs:1543`）与 `Core::events()`（`lib.rs:1593`）的 SQL 可直接搬到只读连接上，不重写语义；`approvals_list` 直接复用 `lib.rs:281` 的现成 EXCEPT 查询。两者都不依赖 `active` / `terminals` 内存字段（`accepting_prompts` 与 `terminal_open` 两个字段在只读模式下退化为 `false`，需在工具返回值里显式标注为不可用，而不是静默返回 `false` 假装真相）。
- **`permission.decision` 的 `reqId` 配对** → **已核验**：五个写入点均带可配对 `reqId`，且 `lib.rs:281` 已有现成的 EXCEPT 查询可复用为 `approvals_list`。无幽灵项风险。
- **`diff_get` 需跑真实 `git`**（`workspace::diff` → `workspace::git`）→ 缓解：只读连接只提供 `worktree_path` 与 `base_ref`，`git` 调用本身不需要 `Core`；但需注意 `workspace::git` 会设置 `core.hooksPath=/dev/null`（`workspace.rs:386`）等环境，复用即可，不自建命令拼接。
- **`rmcp` 引入新的依赖树，可能拖慢 `cargo build` 或与既有 `tokio` features 冲突** → 缓解：`vela-core` 现用 `tokio` features 为 `rt-multi-thread, macros, process, io-util, time, sync`；版本固定到具体 patch，`cargo build` 与依赖检查（确认无 Node/WebView2/Chromium）通过才算完成。
- **只读不等于无害：`diff_get` 与 `verify_evidence` 会暴露私有代码内容** → 缓解：本机 stdio 继承调用方进程身份，无跨机暴露面；`evidence_index` 已复用 `verify.result.artifactPaths` 授权校验（`evidence.rs:82`，1006 已落），越界/未登记路径被拒。审计记录每次读取目标。
- **`approvals_list` 暴露待审操作的目标与理由，可能被外部 Agent 用于推断策略** → 缓解：这是只读面的既定价值（roadmap 明列）；事件只含 `ruleName` / `reason` / `target`，不含策略表全貌；真正的 L3 拦截仍在 `Core::decide` 与 `matching_policy`。
- **`~/.vela/skills/` 真相源升级会与用户手改内容冲突** → 缓解：文件头带 `generated` 来源标记，覆盖前若检测到非生成内容则拒绝覆盖并报错，不静默丢弃用户修改。
- **协议版本漂移**：外部 Agent 用的 MCP 版本与 `rmcp` 3.x 不匹配 → 缓解：`initialize` 阶段按 SDK 约定显式协商，不兼容时明确报错而非降级。
- **只读连接看到的是一个「可能陈旧的快照」**：GUI 正在写时，`tasks.state` 与真实内存态可能有毫秒级差异 → 缓解：工具返回值带 `events.seq` 游标，调用方可自行追平；不假装实时。

## 复用检索

按 `openspec/config.yaml` design 规则要求，记录实际检索与结论。

**检索关键词：** `mcp server rust stdio`、`modelcontextprotocol rust-sdk`、`repo:modelcontextprotocol/rust-sdk`、crates.io `rmcp`。

**候选项目：**

| 项目 | 链接 | 星数 | 许可证 | 最近推送 | 结论 |
| --- | --- | --- | --- | --- | --- |
| 官方 Rust SDK | https://github.com/modelcontextprotocol/rust-sdk | 4224 | Apache-2.0（crates.io 元数据；仓库 LICENSE 记载 MIT→Apache-2.0 迁移中） | 2026-12-14 | **采用**，`rmcp` 3.13.0 |
| fastmcp_rust | https://github.com/Dicklesworthstone/fastmcp_rust | 43 | NOASSERTION | 2026-12-14 | 不采用：许可证无法确定，星数/下载量远低 |
| rmcp（fork） | https://github.com/4t145/rmcp | 72 | Apache-2.0 | 2025-03-28 | 不采用：停滞近 20 个月 |
| gopher-mcp | https://github.com/GopherSecurity/gopher-mcp | 160 | Apache-2.0 | 2026-12-07 | 不采用：C++ SDK，与 Rust 主链不符 |
| mcp-rustdoc-parser | https://github.com/automataIA/mcp-rustdoc-parser | 7 | MIT | 2025-06-15 | 不采用：是具体 MCP server 实现，非 SDK；且已停滞 |

**Windows x64 支持：** `rmcp` 为纯 Rust，官方 SDK 无平台限制；Vela 侧 stdio 需强制 UTF-8（`config.yaml` 红线 1），实现时显式设置编码，不依赖系统默认 GBK。

**固定版本：** 采用具体 patch 版本（`=3.13.0` 或更高已核验 patch），不用浮动范围。

## Migration Plan

无数据迁移（零 schema 变更）。部署步骤：

1. `cargo build` 产出 `vela-mcp.exe`，与 `Vela.exe` / `vela-native.exe` 同目录。
2. 打包脚本把新二进制纳入发布包；依赖检查确认仍无 Node / WebView2 / Chromium。
3. 用户或外部 Agent 显式配置 stdio command 指向 `vela-mcp.exe` 才会启用，默认不启动。

回滚：删除 `vela-mcp.exe` 即可，无状态残留（`audit_logs` 记录保留，不影响功能）。

## Open Questions

- **已结（实测）**：`Core::open` 的 `native.lock` 为**独占、跨进程、非阻塞**锁，因此 `vela-mcp` 走只读连接，不调 `Core::open`。见 Context 与 D2。
- **已结（核验）**：`permission.decision` 的五个写入点均带可配对 `reqId`，`lib.rs:281` 的 EXCEPT 查询可直接复用为 `approvals_list`。
- **已决**：`audit_logs` 无任务调用统一写占位 `mcp-server` 到 `task_id` 与 `session_id`（两列均无外键约束，`001_init.sql:119-120` 已核验）；不建伪 session 行，避免污染 `sessions` 语义。
- **已决**：内置 Skill 真相源放 `~/.vela/skills/`；右侧 Agents 须自行安装，Vela 不自动推送到 `.agents/skills/` 或 `.claude/skills/`。仓库内 `.vela/` 是轻量 Spec 语义，不写。
- **已决**：CI 用 `dtolnay/rust-toolchain@stable` 与 `@nightly`（`ci.yml:70,79`），`Cargo.lock` 已锁；`rmcp` 固定具体版本即可，无需新增 `rust-toolchain.toml`。
- **已决**：`events_query` 加 `limit`（默认 200，上限 500）与 `nextCursor`，复用 `Core::events` 的 `seq > cursor` 语义（`lib.rs:1593`）。不设上限会把调用方上下文塞爆。
- **已决**：`approvals_list` 只返回「有 request 无 decision」的待审项，**不返回**已决或超时项——超时项已被 `permission.decision` 消掉（`lib.rs:286`），不在 EXCEPT 查询结果里。
- **已决**：只读模式下 `Task.accepting_prompts` 与 `Task.terminal_open` 返回 `null` 而非 `false`，并在工具描述里显式说明「只读模式不可用」。理由：把「不知道」伪装成「没有」会让外部 Agent 误判任务可接受追问或终端已开。
