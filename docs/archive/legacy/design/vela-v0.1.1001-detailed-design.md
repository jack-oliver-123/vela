# Vela v0.1.1001 详细设计说明书（Detailed Design Specification）

**文档版本**：v0.1.1001-DD

**上游基线**：`ROADMAP.md`、`docs/roadmap/v0.1.1001.md`–`v0.1.1006.md`、`docs/prd/vela-v0.1.1001-prd.md`、`docs/plan/vela-v0.1.1001-implementation-plan.md`、`docs/ARCHITECTURE.md`、`DESIGN.md`、`AGENTS.md`

**适用范围**：v0.1.1001 Windows Web MVP（浏览器 `apps/web` + Windows `velad` + 单个真实外部 ACP Agent）。后续版本章节的归属见 §0。

## 0. 版本范围与章节归属

本详设服务 **`v0.1.1001` Windows Web MVP**：`velad` 仅监听 `127.0.0.1`，`apps/web` 在浏览器中连接，接入 1 个真实外部 ACP Agent，完成建 Worktree、提示词与转录、基础审批、Diff 审查与本地提交。本版只实现路线图 1001 列出的范围；本文保留的其他章节是后续版本的详细设计，不因写在同一份文档里就计入 1001 交付。

- **`v0.1.1002`**：完整 Web 闭环（刷新、续传与重启恢复、批注、回滚、输入与信任扩展、Web 发布、渲染性能与多任务 Web 回归），以及可选 Herdr 只读观察适配。
- **`v0.1.1003`**：Rust 桌面壳（Tauri 2）、Windows Job Object 进程树回收、DPAPI 凭据、托盘与全局快捷键。
- **`v0.1.1004`**：双引擎与并行编排（自研 `vela-agent` 内核 + 外部 ACP Agent、Mission Control、多 Worktree）。
- **`v0.1.1005`**：WSL 混合环境与质量闭环。
- **`v0.1.1006`**：高阶智能协调。

`v0.1.1002` 的可选 Herdr 观察适配以 [Herdr Core fork](https://github.com/jack-oliver-123/herdr-core) 与 [上游 Herdr Core](https://github.com/herdrdev/herdr-core)（Apache-2.0）为对象。Core 是外部进程，Vela 不 fork Core 进程、不 vendor、不新增运行时依赖，只做可关闭的本地适配器：通过本机命名管道只读获取已运行 Core 的已有终端快照。设计上不启动进程、不修改终端、不接管 ACP 审批或任务状态；这些无副作用项与未安装、未运行、接口不兼容时的降级行为仍需按 1002 的 PoC 实测确认，确认前不写入对上游的 API 承诺。上游 `v0.1.23` 对应提交 [`d21484342a1431b018f41e753b328ad049983649`](https://github.com/herdrdev/herdr-core/commit/d21484342a1431b018f41e753b328ad049983649) 只是候选（当前 fork 无此 tag），最终固定经 Windows x64 实测的完整提交 SHA。

### 0.1 章节归属

| 章节 | 1001 口径 | 后续归属 |
| :--- | :--- | :--- |
| §1.1 运行时进程模型 | 浏览器客户端 + Windows `velad` | 桌面壳 1003；WSL `velad` 1005 |
| §1.2 单实例与鉴权 | 锁文件、Token、Origin、健康守护 | Tauri 保活与托盘 1003 |
| §2 SQLite 数据库 | DDL 与 WAL 在 1001 建库生效 | `env_kind='wsl'` 1005；`usage_ledger` 成本账本 1005（1001 建表不写入） |
| §3.1 REST 契约 | 冻结路径、DTO 与错误形状，按路线图实现子集 | 多仓/Junction/Elicitation/Verify/Rollback 1002；`doctor` 1003 基础版 / 1004 MCP 检查 / 1005 WSL 检查；`sleep`/`compact` 1004 |
| §3.2 WS 事件流 | 冻结 9 类事件形状、`events.seq`、`after_seq`、`sync.complete` | 9 类事件完整覆盖、五态、刷新/断线/重启对账 1002 |
| §4.1 Worktree 创建 | 单仓、短路径 Worktree、停止与清理边界 | 多仓、Worktree/Local、Junction、`copyFiles`、槽位端口、DB Schema 注入 1002 |
| §4.2 Job Object | 仅保留停止与安全清理边界 | Job Object 与进程树回收 1003；1001/1002 不做 Node 侧替代实现 |
| §4.3 Diff 与 Checkpoint | 三态合并 Diff、本地提交 | 行级批注、Checkpoint 回滚工作台 1002 |
| §5.1 ACP 适配边界 | 冻结边界，只接单个外部 ACP Agent | ACP v1/v2 能力协商 1002；自研内核 1004 |
| §5.2 Policy Evaluator | L3 硬拒绝、基础允许/拒绝、反静默与分表 | 四级矩阵、三选项、超时恢复 1002 |
| §6 自研内核 | 不实现 | 自研 Vela Agent 内核 1004 |
| §7 前端 | 单侧栏、对话流、工具折叠、审批卡、基础 Diff | 命令面板与应用内快捷键 1002；桌面全局快捷键 1003；WSL 切换器 1005；Shell：1001 无；1002 只读日志与命令输出（非交互）；1004 可交互终端 |
| §8 PoC | PoC-3（PoC-4 的 5×50 并发压测归 1002） | PoC-2 属 1002；PoC-1、PoC-5 属 1003 |

### 0.2 1001 必须冻结的接口

以下四项在 1001 只冻结形状与边界，不新增功能实现。冻结的目的是让 1002 的完整 Web 闭环、1003 的桌面壳、1004 的双引擎与 1005 的 WSL 复用同一套契约，而不是各自分叉协议、策略或生命周期语义。

1. **本地传输只走 loopback REST/WS，DTO 不含桌面壳特有字段。** `velad` 只绑定 `127.0.0.1`，HTTP 统一挂在 `/api/v1`，事件统一走 `/ws`；除静态页面资源与 `POST /api/v1/bootstrap` 兑换端点外，所有 `/api/v1` 业务请求与 WS 握手必须携带 Token，并校验 Origin。本机验收的静态托管会向页面注入 192-bit 单次引导码（60 秒有效、最多 512 条、要求 loopback + same-origin），页面用它兑换 Token；该能力仅用于本机验收，正式 Web 发布归 1002。前端与桌面壳只消费 `packages/protocol` 中的 DTO，DTO 不出现窗口状态、托盘、DPI、原生句柄等只有桌面壳才理解的字段。

   当前代码对应：`packages/velad/src/main.ts` 的 `main()`（`app.listen({ host: '127.0.0.1', port })`）；`packages/velad/src/server.ts` 的 `createServer()` 与 `onRequest` 钩子（Token/Origin 校验）、`/api/v1/*` 路由与 `/ws` 路由；`packages/protocol/src/index.ts` 的 `PROTOCOL_VERSION`、`Task`、`Repository`、`HealthResponse`、`NormalizedEvent`；`apps/web/src/lib/api.ts` 的 `request()`。这些 DTO 目前均为纯数据，没有 Tauri 字段。

   冻结原因：1003 复用 `apps/web` 构建产物与同一套 REST/WS 契约；1005 的前端也经 localhost 连接同源 `velad`。若 1001 让桌面字段进入 DTO，后续两个版本都会被迫改协议。

2. **策略裁决与 ACP `PermissionPrompt` 形状之间保留适配层。** Policy Evaluator 只输出稳定裁决（`decision / riskLevel / ruleName / reason / actionPattern`），不认识 ACP 的 `PermissionOption`、`optionId` 或 `kind`；ACP 适配层只负责把 ACP 请求翻译成策略动作，再把语义化的 `PermissionChoice` 映射回 ACP 响应。任何一侧变化都不得穿透到另一侧。

   当前代码对应：`packages/velad/src/policy.ts` 的 `evaluatePolicy()` 与 `PolicyEvaluation`；`packages/velad/src/runtime.ts` 的 `permissionAction()`、`handlePermission()`、`decidePermission()`；`packages/velad/src/acp-agent.ts` 的 `PermissionPrompt`、`choosePermissionOption()`；`packages/protocol/src/index.ts` 的 `PermissionChoice` 与 `permission.request` 载荷。`PermissionPrompt.options` 仍是 ACP SDK 类型，只允许存在于 `velad` 内部，不进入 `packages/protocol`；`allow_session` 由 Vela 的 `session_grants` 实现，不得透传为 ACP 的 `allow_always`。

   冻结原因：外部 ACP Agent 的审批选项形状由协议与具体 Agent 决定，策略红线则必须跨引擎、跨版本稳定。1004 接入自研内核后仍复用同一裁决；适配层是唯一允许变化的接缝。

3. **前端快捷键与命令走可替换的 command registry。** 组件只派发稳定的命令 ID，快捷键表把按键映射到命令 ID；应用内命令面板、桌面全局快捷键与测试都调用同一 registry，不直接在组件里写业务分支。

   当前代码对应：`apps/web/src/lib/commands.ts` 已提供 `createCommandRegistry()` 与 `layout.toggleSidebar` / `layout.toggleReview`，`apps/web/src/App.vue` 已改用该 registry（`commands.onKeydown`、`commands.execute`）；`apps/web/src/components/ApprovalCard.vue` 仍直接处理 `Enter`/`Esc`，`apps/web/src/components/Composer.vue` 仍直接处理 `Ctrl/⌘+Enter`，这两处尚未收敛，列为合并后补丁（1002 前补齐）。

   冻结原因：1002 要加应用内命令面板与键盘交互，1003 要把同一组动作接到 Windows 全局快捷键。若 1001 不定命令 ID 与 registry 形状，两个版本会各写一套快捷键分支，行为与可发现性都会漂移。1001 只冻结 ID 与接口，不实现命令面板。

4. **槽位释放走 teardown，而不是删除任务行。** 任务停止的语义是：停止会话/Agent、释放端口、将 `tasks.slot` 置 `NULL`、按信任状态执行仓库 `teardown`、检查 Git/端口/句柄，再决定是否移除 Worktree。删除任务行是 teardown 之后的独立清理动作，不能作为释放槽位的手段。此处的 teardown 指槽位与生命周期释放；`.vela.yaml` 中的仓库级 `teardown` 钩子是同名不同义的另一件事，只在仓库已信任时执行。

   当前代码对应：`packages/velad/src/runtime.ts` 的 `deleteTask()` / `teardownTask()` 顺序为停止 Agent → 检查端口 → `db.releaseTaskSlot()` → `removeWorktreeWithRetry()` → `db.clearTaskWorktree()`；任务行、`events` 与分支保留，删除任务不再直接 `DELETE FROM tasks`。1001 已实现该 teardown 语义；仓库级 `lifecycle` 钩子在 1001 仍不加载。

   冻结原因：1002 的断线恢复与孤儿 Worktree 对账、1003 的进程树回收门槛都需要一个可观察、可审计的 teardown 阶段；直接删行会同时丢掉 `events`、审计与失败现场。槽位唯一索引也只有在显式置 `NULL` 时才能表达“已释放但任务历史仍在”。

## 1. 总体进程拓扑与启动保活设计

### 1.1 运行时进程模型

**版本归属**：本节描述的是系列目标拓扑。v0.1.1001 只交付浏览器客户端 + Windows `velad` 两类进程；`apps/desktop` 归 v0.1.1003，WSL `velad` 归 v0.1.1005。

Vela 将“界面呈现”与“长时任务运行时”物理隔离，存在三类独立进程：

1. **桌面壳 / 浏览器客户端（`apps/desktop` / `apps/web`）**：无状态 UI 进程，可随时关闭或刷新，不持有任何 Agent 子进程或文件句柄。（桌面壳 `apps/desktop` 归属 v0.1.1003；1001 仅交付 `apps/web` 浏览器端。）

2. **宿主机守护进程（Windows `velad`）**：单实例常驻后台，仅绑定 `127.0.0.1:<port>`（默认 `47810`，冲突时自动探测递增并写入运行时锁文件）。

3. **WSL 同源守护进程（WSL `velad`，按需拉起）**：当用户切换到某个 WSL 发行版时，由宿主机 `velad` 或 `vela` CLI 通过 `wsl.exe -d <distro>` 在 WSL 原生文件系统内启动同源 `velad`（绑定 `127.0.0.1:<wsl_port>`），依赖 WSL2 自动 localhost 端口转发，前端透明直连，**彻底避免跨 `/mnt/c` 与 `\\wsl$` 读写仓库**。（归属 v0.1.1005；1001/1002 不实现 WSL 环境切换。）

### 1.2 单实例防双开与健康守护

* **锁文件契约**：`velad` 启动时以原子方式写入 `%USERPROFILE%\.vela\velad.lock.json`（含 `pid`、`port`、`token`、`startedAt`、`version`）。

  * 启动前先探测已有锁文件中的 `pid` 是否存活且 `GET /api/v1/health` 返回 `200`；若存活则直接复用并退出，若为僵尸锁文件则覆写接管。

* **本地鉴权防护**：虽然仅监听 `127.0.0.1`，但为防止浏览器恶意网页跨站访问本地守护进程，`velad` 启动时生成 32 字节随机 `authToken` 写入锁文件（权限仅当前用户可读）；所有 REST 与 WebSocket 请求必须携带 `X-Vela-Token` 或握手 Token，并严格校验 `Origin` 白名单（`tauri://localhost`、`http://127.0.0.1:*`、`http://localhost:*`）。

* **Tauri 2 保活逻辑**：桌面端启动时先检查 `velad` 健康接口，未就绪则以分离后台进程（`CREATE_NO_WINDOW | DETACHED_PROCESS`）拉起 `velad` 并轮询至就绪（目标 `< 1s`）；用户点右上角 `×` 时最小化至系统托盘，仅在托盘显式点“完全退出”时询问是否保持后台任务运行。（归属 v0.1.1003；1001/1002 不实现桌面保活与托盘。）

## 2. SQLite 数据库详细设计（WAL 模式）

数据库路径：`%USERPROFILE%\.vela\vela.db`（WSL 环境对应 `~/.vela/vela.db`）。初始化强制执行：
`PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;`

**版本归属**：本 DDL 在 v0.1.1001 即建库生效（`packages/velad/sql/001_init.sql`）。`env_kind='wsl'` / `wsl_distro` 到 v0.1.1005 才写入；`usage_ledger` 在 1001 建表但不写入，Token 成本账本归 v0.1.1005。1001 不因表已存在而实现对应功能。

### 2.1 核心表结构（DDL 契约）

```
-- 1. 已注册仓库表
CREATE TABLE repositories (
  id                  TEXT PRIMARY KEY,
  name                TEXT NOT NULL,
  root_path           TEXT NOT NULL UNIQUE,
  env_kind            TEXT NOT NULL CHECK (env_kind IN ('windows', 'wsl')),
  wsl_distro          TEXT,
  default_base_ref    TEXT NOT NULL DEFAULT 'origin/main',
  trusted_config_hash TEXT,               -- .vela.yaml 可执行段 SHA-256，变更即重新冻结
  trusted_at          INTEGER,
  created_at          INTEGER NOT NULL
);

-- 2. 任务主表（五态状态机 + 隔离资源）
CREATE TABLE tasks (
  id                  TEXT PRIMARY KEY,   -- 8位短ID，用于 wt\<id> 与 DB_SCHEMA
  repo_id             TEXT NOT NULL REFERENCES repositories(id),
  mode                TEXT NOT NULL CHECK (mode IN ('vela', 'agents')),
  exec_mode           TEXT NOT NULL CHECK (exec_mode IN ('worktree', 'local')),
  sandbox_tier        TEXT NOT NULL CHECK (sandbox_tier IN ('readOnly', 'workspaceWrite', 'externalSandbox')),
  engine_id           TEXT NOT NULL,      -- 'vela-builtin' 或注册的外部 ACP Agent ID
  title               TEXT NOT NULL,
  branch_name         TEXT,
  base_ref            TEXT,
  worktree_path       TEXT,               -- 如 C:\Users\xxx\.vela\wt\a1b2c3d4
  slot                INTEGER,            -- 活跃端口槽位（休眠/完成后释放为 NULL）
  ports_json          TEXT NOT NULL DEFAULT '{}',
  state               TEXT NOT NULL CHECK (state IN ('WORKING','NEEDS_YOU','VERIFYING','READY_FOR_REVIEW','SLEEPING_DONE')),
  unread_attention    INTEGER NOT NULL DEFAULT 0,
  created_at          INTEGER NOT NULL,
  updated_at          INTEGER NOT NULL
);
CREATE INDEX idx_tasks_state_updated ON tasks(state, updated_at DESC);
CREATE UNIQUE INDEX idx_tasks_active_slot ON tasks(slot) WHERE slot IS NOT NULL;

-- 3. 会话表（支持同任务换引擎 Handoff）
CREATE TABLE sessions (
  id                  TEXT PRIMARY KEY,
  task_id             TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  engine_id           TEXT NOT NULL,
  external_session_id TEXT,               -- 外部 ACP Agent 返回的 sessionId
  model_id            TEXT,
  reasoning_effort    TEXT CHECK (reasoning_effort IN ('low', 'medium', 'high')),
  memory_capture_on   INTEGER NOT NULL DEFAULT 1,
  last_event_seq      INTEGER NOT NULL DEFAULT 0,
  created_at          INTEGER NOT NULL
);

-- 4. 归一化事件账本（唯一真相源，支持 after_seq 增量续传）
CREATE TABLE events (
  seq                 INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id             TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  session_id          TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  kind                TEXT NOT NULL,      -- 9类标准内部事件枚举
  payload_json        TEXT NOT NULL,
  created_at          INTEGER NOT NULL
);
CREATE INDEX idx_events_task_seq ON events(task_id, seq);

-- 5. Checkpoint 快照表
CREATE TABLE checkpoints (
  id                  TEXT PRIMARY KEY,
  task_id             TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  turn_index          INTEGER NOT NULL,
  git_ref             TEXT NOT NULL,      -- refs/vela/checkpoints/<task_id>/<turn>
  event_seq           INTEGER NOT NULL,
  summary             TEXT,
  created_at          INTEGER NOT NULL
);

-- 6. 安全策略物理分表（严禁审批响应写入 operator_policies）
CREATE TABLE operator_policies (
  id                  TEXT PRIMARY KEY,
  scope               TEXT NOT NULL DEFAULT 'global',
  action_pattern      TEXT NOT NULL,      -- 如 'fs.read:~/.ssh/**' 或 'shell:git push --force*'
  decision            TEXT NOT NULL CHECK (decision IN ('Allow', 'Ask', 'Deny')),
  reason              TEXT NOT NULL,
  created_at          INTEGER NOT NULL
);

CREATE TABLE session_grants (
  id                  TEXT PRIMARY KEY,
  session_id          TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  action_pattern      TEXT NOT NULL,      -- 仅允许放行 L1 本地可逆操作
  granted_at          INTEGER NOT NULL
);

-- 7. Flight Recorder 行为审计与 Token 成本账本
CREATE TABLE audit_logs (
  id                  INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id             TEXT NOT NULL,
  session_id          TEXT NOT NULL,
  action_type         TEXT NOT NULL,      -- shell / fs_write / permission / verify
  command_or_target   TEXT NOT NULL,
  policy_decision     TEXT NOT NULL,
  exit_code           INTEGER,
  duration_ms         INTEGER,
  created_at          INTEGER NOT NULL
);

CREATE TABLE usage_ledger (
  id                  INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id             TEXT NOT NULL,
  session_id          TEXT NOT NULL,
  engine_id           TEXT NOT NULL,
  model_id            TEXT NOT NULL,
  cached_input_tokens INTEGER NOT NULL DEFAULT 0,
  fresh_input_tokens  INTEGER NOT NULL DEFAULT 0,
  output_tokens       INTEGER NOT NULL DEFAULT 0,
  estimated_cost_usd  REAL NOT NULL DEFAULT 0,
  created_at          INTEGER NOT NULL
);

```

## 3. `velad` 本地通信协议详设（REST + WebSocket）

### 3.1 核心 REST API 契约（前缀 `/api/v1`）

| 分类 | 方法与路径 | 核心职责 | 
| ----- | ----- | ----- | 
| 系统与体检 | `GET /health`、`POST /doctor` | 存活检测；返回 Git、Junction、WSL、ACP、SQLite 结构化体检报告 | 
| 仓库与信任 | `GET /repos`、`POST /repos`、`POST /repos/:id/trust` | 仓库注册、读取 `.vela.yaml` 预览并写入 `trusted_config_hash` | 
| 任务生命周期 | `GET /tasks`、`POST /tasks`、`POST /tasks/:id/sleep`、`DELETE /tasks/:id` | 看板查询、异步建 Worktree、休眠释放子进程、强杀进程树并清理 | 
| 会话与追问 | `POST /tasks/:id/prompt`、`POST /tasks/:id/cancel`、`POST /tasks/:id/compact` | 发送指令（含 `@` 引用与打包 Diff 批注）、中断、手动压缩 | 
| 审批与提问 | `POST /permissions/:reqId/decide`、`POST /elicitations/:reqId/respond` | 回传 `allow_once / allow_session / deny` 或 Elicitation 选项 | 
| 审查与交付 | `GET /tasks/:id/diff`、`POST /tasks/:id/verify`、`POST /tasks/:id/rollback`、`POST /tasks/:id/git/commit` | 三态合并 Diff、触发 `fast/full` 验收、Checkpoint 回滚、一键提交 | 

**版本归属**：本表是跨版本路径契约，不是 1001 的交付清单。1001 的实现入口以 `packages/velad/src/server.ts` 的 `createServer()` 为准；路线图要求 1001 交付健康检查、仓库注册/信任、任务创建/提示/取消/删除、归一化事件读取、Diff、提交与审批回传，代码中已存在的 checkpoints / verify / rollback / ide 入口不计入 1001 DoD，其完整验收归 v0.1.1002。`POST /doctor` 归 1003 基础、1004 MCP 检查、1005 WSL 检查；`sleep`/`compact` 归 1004。1001 冻结路径、DTO 与错误形状，后续版本不得改名或改变语义。

### 3.2 WebSocket 增量事件流（`GET /ws?after_seq=<n>&task_id=<optional>`）

* **续传契约**：客户端连上后先同步补发 `events WHERE seq > after_seq ORDER BY seq ASC`（分批每帧最多 200 条），补齐完毕后发送 `{ "type": "sync.complete", "latest_seq": N }`，再切入实时推送。该 `after_seq` 重放、每批 200 条与 `sync.complete` 在 1001 已实现；1002 增加 `resume`、完整零丢失与 daemon/ACP 重启恢复。

* **心跳契约**：每 `15s` 发送 `ping/pong`，连续 2 次超时由前端自动指数退避重连（`500ms → 1s → 2s → 5s`）。

* **9 类标准归一化内部事件**：

  1. `message.delta`：`{ role, chunk, turnId }`（流式文本增量）

  2. `tool.call`：`{ callId, name, summaryLabel, argsPreview }`（用于渲染无边框灰字折叠行）

  3. `tool.result`：`{ callId, status, durationMs, truncated, outputPreview }`

  4. `permission.request`：`{ reqId, riskLevel, ruleName, target, reason, allowSessionOption, options }`

  5. `permission.decision`：`{ reqId, decision, note, decidedBy }`

  6. `elicitation.request`：`{ reqId, prompt, schema, multiSelect }`

  7. `verify.result`：`{ tier, stepName, status, durationMs, logTail, artifactPaths[] }`

  8. `checkpoint.created`：`{ checkpointId, turnIndex, gitRef, summary }`

  9. `task.state_changed`：`{ prevState, nextState, reason }`

**版本归属**：1001 包含 `after_seq` 重放、每批 200 条与 `sync.complete`，并冻结 9 类事件形状与 `events.seq`；1002 增加 `resume`、完整零丢失、五态任务、刷新、断线、daemon/ACP 重启恢复与孤儿 Worktree 对账。`packages/protocol` 已声明 WS 客户端 `resume` 消息，但当前 `createServer()` 只处理 `pong`，续传只认查询参数 `after_seq`；`resume` 的收口归 1002，1001 不新增该处理。

## 4. 工作区隔离引擎详设（`packages/worktree-win`）

### 4.1 Worktree 创建与双轨初始化时序

**版本归属**：1001 交付单仓、短路径 Worktree 与停止/清理边界；现有代码中的基础槽位/端口探测可复用，但不计入 1001 DoD。多仓注册、`Worktree / Local` 双模式、外部 Worktree 纳管、`.vela.yaml` / `.vela.local.yaml` 合并、Junction 优先、`copyFiles` 白名单、槽位端口探测与 DB Schema 注入归 v0.1.1002。现有 `packages/worktree-win/src/worktree.ts` 的 Junction/copyFiles 实现可在 1002 复用。

1. 生成 8 位短 ID（如 `a1b2c3d4`），目标路径固定为 `%USERPROFILE%\.vela\wt\<id>`（确保绝对路径 `< 60` 字符，彻底规避 Windows 260 字符上限）。

2. 异步执行 `git fetch origin`（失败不阻断离线创建）→ `git worktree add -b vela/<slug>-<id> <worktree_path> <base_ref>`。

3. 解析 `.vela.yaml` + `.vela.local.yaml`：

   * **`sharedDirectories`**：在 Windows 下调用 `fs.symlinkSync(src, dest, 'junction')`（无需管理员权限），在 WSL 下建标准 symlink；若目标跨盘符或失败则降级为异步拷贝并写告警日志。强校验禁止路径匹配 `**/target` 或 `**/build`。

   * **`copyFiles`**：按白名单逐文件拷贝至新 Worktree 对应相对路径。

4. **槽位端口探测**：在 SQLite 事务内获取最小未占用正整数 `slot`；对 `.vela.yaml` 中每个端口项从 `base + slot` 起执行 `net.createServer().listen(port, '127.0.0.1')` 探测，冲突则顺延 `+10` 直到空闲，写入 `tasks.ports_json` 并拼装进程环境变量。

### 4.2 Windows 进程树绑定与防 `EBUSY` 销毁

**版本归属与实现红线**：Windows Job Object 与进程树回收的实现归属 v0.1.1003（Rust `windows-rs`）。1001/1002 只保留停止与安全清理边界，不做 Node N-API、`taskkill /T` 或其他 Node 侧替代实现。受管 Worktree 的正式发布门槛同样推迟到 v0.1.1003 原生验收通过。

* **进程树绑定（实现归属 v0.1.1003）**：在 Windows 下通过 Rust `windows-rs` 辅助二进制创建带 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 标志的 **Windows Job Object**，每个 Worktree 对应一个独立 Job 句柄，所有由该任务派生的验收脚本、Dev Server 与外部 ACP 子进程全部加入该 Job。Node N-API 不再作为 1001/1002 的实现路径，1001/1002 也不使用 `taskkill /T` 替代。

* **安全销毁序列**：

  1. 停止文件监听器（`chokidar` / `ReadDirectoryChangesW`）。

  2. 调用 `TerminateJobObject` 一次性终止整棵进程树（包括 `mvn` 衍生的 `java.exe` 与 `pnpm` 衍生的 `node.exe`）。

  3. 1001 的顺序是：停止 Agent → 检查端口 → 释放 slot → `git worktree remove`（不传 `--force`）；脏工作区返回 409 并保留现场，用户清理后重试。`--force` 与前端二次确认不在 1001 实现。

  4. 先释放 SQLite 槽位 `slot = NULL`，再执行 Git 清理；`lifecycle.teardown` 钩子 1001 不加载，执行归 1002。

### 4.3 三态合并 Diff 与隐藏 Checkpoint 原理

**版本归属**：1001 交付相对 `base_ref` 的三态合并 Diff 与本地提交；隐藏 Checkpoint 的按轮次回滚与行级批注工作台归 v0.1.1002。`packages/worktree-win/src/checkpoint.ts` 的现有实现可在 1002 复用，但不计入 1001 DoD。

* **三态合并 Diff**：不依赖 `git diff` 单一视图，而是组合 `git diff <base_ref>`（含已提交 + 已暂存 + 未暂存）与 `git ls-files --others --exclude-standard`（新增未追踪文件），按文件计算新增/删除行数并支持单文件懒加载，超过 2,000 行的文件返回 `truncated: true` 保护前端 60fps。

* **隐藏 Checkpoint**：每轮 `session/prompt` 前，使用临时独立索引文件 `GIT_INDEX_FILE=<tmp>` 执行 `git add -A` → `git write-tree` → `git commit-tree` → `git update-ref refs/vela/checkpoints/<task_id>/<turn> <oid>`。**完全不污染用户工作区暂存区与提交历史**；回滚时执行 `git read-tree --reset -u <oid>` 并清理多余未追踪文件，同时将 `sessions.last_event_seq` 标记软回退。

## 5. ACP v1/v2 统一编排与安全策略引擎详设

### 5.1 统一 `AgentAdapter` 接口边界

**版本归属与代码现状**：1001 冻结该边界并只接 1 个外部 ACP Agent；ACP v1/v2 能力协商、结构化 Elicitation 与 `@` / `/` 输入归 v0.1.1002；自研 `vela-agent` 作为同进程引擎归 v0.1.1004，1001 不实现双引擎路由。路线图以 `AgentAdapter` 作为边界名；当前 1001 代码尚未抽出同名接口，实际边界是 `packages/velad/src/acp-agent.ts` 的 `AcpAgent` 与 `AgentCallbacks`。本详设不声称该具名接口已存在，待后续版本收口。

无论底层是同进程自研 `vela-agent` 还是外部子进程 ACP Agent，`velad` 只通过单一抽象接口驱动：

* `start(cwd, env, mcpServers, systemPrompt)`

* `resume(externalSessionId, cwd, mcpServers, systemPrompt, additionalDirectories)`（强制重传，彻底修复部分 ACP 实现 `session/load` 丢上下文的缺陷）

* `sendPrompt(contentBlocks)` / `cancel()` / `respondPermission(reqId, decision)` / `respondElicitation(reqId, answers)`

* 通过 `initialize` 返回的 `protocolVersion` 与 `capabilities` 自动分流 v1/v2 报文差异，向下屏蔽协议细节，向上只发 9 类归一化内部事件。

### 5.2 Policy Evaluator 裁决流水线（防篡改 & 反静默）

**版本归属**：1001 只实现 L3 硬拒绝、`Ask` / `Deny` 的规则名与原因显式透传、基础允许/拒绝，以及 `operator_policies` / `session_grants` 物理分表；四级档位/规则矩阵、审批三选项与超时恢复的完整验收归 v0.1.1002。下述流水线是系列目标契约，1001 不得省略反静默与分表约束。

当任意引擎请求执行工具或外部 ACP 触发 `session/request_permission` 时，严格按以下 4 步顺序裁决：

1. **L3 硬红线优先匹配（`operator_policies`）**：命中任何 `Deny` 规则（如路径越界到 Worktree 外、读取 `~/.ssh`、`git push --force`、修改 `.git/config`）→ 立即返回 `Deny`，并**强制写入带规则名与原因的事件推至前端**，严禁跳过。

2. **任务执行档位检查（`sandbox_tier`）**：若任务处于 `readOnly` 档位且操作属于写文件/执行修改类命令 → 直接拦截并提示用户切换至 `workspaceWrite`。

3. **L0 自动放行 & L1 会话授权检查（`session_grants`）**：L0 只读操作自动 `Allow`；L1 本地可逆操作先查 `session_grants`，命中则自动 `Allow` 并在写操作前确保已有当前轮 Checkpoint（Checkpoint 前置属 v0.1.1002；1001 不实现）。

4. **挂起审批（`NEEDS_YOU`）**：未命中自动放行的 L1/L2 操作，将任务状态原子流转为 `NEEDS_YOU`，写入 `permission.request` 事件并触发基础站内提醒（Windows Toast 归 v0.1.1003；完整站内未读角标归 v0.1.1002）；挂起请求持有 Promise 等待前端 `/decide` 回调（支持用户点击“本会话放行同类”时仅向 `session_grants` 插入 L1 规则，**绝不触碰 `operator_policies`**）。

## 6. 自研 Vela Agent 内核详设（`packages/vela-agent`）

**版本归属**：本章整体归 v0.1.1004；1001/1002/1003 不实现自研内核、多厂商路由、`/status`、`/compact` 与统一 MCP Client。保留于此作为双引擎目标的详细设计，避免后续重写契约。

### 6.1 Prompt 组装顺序与 KV-Cache 稳定前缀

为确保 100:1 输入输出比下的缓存命中率，每次向模型发请求时严格按以下不可变前缀结构拼接：

1. **静态区（Cache Breakpoint 1）**：`System Prompt`（固定模板，**严禁含时间/端口/状态**）+ `工具 Schema 列表`（按工具名字典序固定排序，会话内不动态增删）。

2. **仓库稳定区（Cache Breakpoint 2）**：仓库 `AGENTS.md` + 轻量记忆索引 `INDEX.md`（P1 启用）。

3. **追加历史区（Append-Only）**：对话消息与工具调用轨迹；动态信息（当前时间、最新 Git 状态变化、用户临时切换档位）**只追加在最新一条 `user` 消息尾部**。

### 6.2 三层上下文治理水位线策略

* **源头限流**：内置 `read_file`（默认最多 300 行，支持 `startLine/endLine`）、`grep`（最多 100 条命中）、`shell`（输出超 20KB 保留头尾并写入临时日志路径），超限时返回显式提示（`[已截断：共 1,420 行，当前显示 1-300 行，请按行号分段读取]`）。

* **水位线 1（占用达窗口 65%）：批量 Tool-Result Clearing**

  * 保留最近 4 轮的完整 `tool_result`，将更早轮次中大于 1KB 的 `tool_result` 一次性替换为 `[已清理：<tool_name>(<target>)，如需重看请重新调用]`，保留 `tool_use` 轨迹。一次性批处理后重建缓存断点，避免逐轮打穿缓存。

* **水位线 2（占用达窗口 85% 或用户执行 `/compact`）：高保真 Compaction**

  * 调用轻量摘要模型（或当前模型）将早期对话折叠为固定 4 段结构化接力块：`已确认架构决策 / 已修改文件清单 / 未解决报错与根因 / 下一步待办`，保留最近 2 轮原文继续推理。

### 6.3 统一 MCP Client 与预置模板

* `velad` 维护一份全局 + 仓库级 MCP 注册表（stdio / Streamable HTTP），自研内核直接复用同一套 MCP 连接池；外部 ACP Agent 在 `session/new` 时由 `velad` 自动转换为 ACP `mcpServers` 字段下发。

* 内置 **Serena MCP** 与 **Playwright MCP** 两套预置模板（一键填入启动命令与仓库路径变量），并在 `vela doctor` 中检测对应运行时（`uvx` / `npx`）是否可用。

## 7. 前端状态管理与高性能渲染详设（`apps/web`）

**版本归属**：1001 交付单侧栏、对话流、工具折叠、审批卡与基础 Diff/提交；命令面板、应用内快捷键与虚拟滚动优化归 v0.1.1002；桌面系统级快捷键归 v0.1.1003；Windows/WSL 环境切换器归 v0.1.1005；Shell：1001 无；1002 只读日志与命令输出（非交互）；1004 可交互终端。1001 的可见操作入口不依赖桌面壳。

### 7.1 Pinia Store 职责切分

* `useRuntimeStore`：管理当前连接环境（`Windows 本地` / `WSL:<distro>`）、WebSocket 连接态（`connected / reconnecting`）、全局 `last_seq` 与 `velad` 健康状态。

* `useWorkspaceStore`：管理已注册仓库列表、五态任务列表、待审批总数角标（驱动双段胶囊 `Agents` 琥珀角标；Windows 任务栏角标归 v0.1.1003）。

* `useSessionStore`：按 `taskId` 缓存归一化事件流，聚合连续 `message.delta` 与配对 `tool.call + tool.result` 为轻量渲染项（RenderItem），绝不把原始高频 JSON 帧直接塞进 Vue 响应式深代理（使用 `shallowRef`）。

* `useReviewStore`：管理当前任务的合并 Diff 文件树、行级批注暂存队列（`draftComments[]`）、`Verify` 日志与证据截图列表（Verify 属 1002，证据型 Artifacts 属 1005）。

### 7.2 60fps 流式渲染与交互保障

* **帧级批合并**：WebSocket 收到高频 `message.delta` 时写入内存缓冲队列，通过 `requestAnimationFrame`（约 `16ms`）每帧批量 flush 一次到 `shallowRef` 数组，避免 5 个并发 Agent 触发每秒数百次 DOM 重排。

* **虚拟滚动与智能吸附**：`TranscriptStream` 使用 `TanStack Virtual` 动态测量行高；维护 `isPinnedToBottom` 状态，流式新增时仅当 `isPinnedToBottom === true` 才滚动到底部，用户一旦向上滚轮超过 `24px` 立即解除吸附并浮出“回到底部”胶囊。

* **行级批注打包格式**：点击底部深炭黑悬浮胶囊时，按统一 Markdown 结构打包所有暂存批注（`文件路径 + 行号范围 + 原始代码片段 + 修改要求`）并作为单条 `prompt` 发给对应 Agent，提交后清空暂存队列。

## 8. 关键技术风险与 PoC 清单（按版本）

**版本归属**：PoC-3 是 1001 前置；PoC-4 的 WAL 建库在 1001 生效，并发压测归 1002；PoC-2 归 v0.1.1002；PoC-1、PoC-5 归 v0.1.1003。1001/1002 不得以 Node 侧替代实现代替 PoC-1，受管 Worktree 正式发布门槛见 §4.2。

在正式铺开业务代码前，按下表在对应版本完成极小 PoC（均可在独立临时脚本验证）：

| 序号 | 版本归属 | 风险点 | PoC 验证动作 | 通过标准 |
| ----- | ----- | ----- | ----- | ----- |
| **PoC-1** | v0.1.1003 | Windows 进程树强杀防 `EBUSY` | 在 Job Object 内起一个 Maven/Vite 子进程链，调用 `TerminateJobObject` 后立刻删目录 | 子孙进程 `java.exe` / `node.exe` 全部退出，删除目录 0 次 `EBUSY` |
| **PoC-2** | v0.1.1002 | Junction 共享 `node_modules` 兼容性 | 对真实 Vue 3 + Vite 项目建 Directory Junction 共享 `node_modules` 并启动 `pnpm dev` + `pnpm typecheck` | Vite HMR 与 TypeScript 路径解析无报错、无重复实例化冲突 |
| **PoC-3** | v0.1.1001 | 真实 ACP 子进程双工通信 | 用 `@agentclientprotocol/sdk` 在 Windows 下拉起 1 个真实 ACP Agent（如 Gemini CLI / Claude Agent）跑 `initialize → session/new → prompt → permission` | 全链路 UTF-8 无乱码，审批回调与中断正常 |
| **PoC-4** | v0.1.1002 | SQLite WAL 高并发事件写入 | 模拟 5 个任务同时以 `50 events/s` 写入 `events` 表，同时并发执行 `after_seq` 查询 | 0 次 `SQLITE_BUSY`，单次写入延迟 `< 5ms` |
| **PoC-5** | v0.1.1003 | WebView2 并发流式 60fps | Tauri 2 窗口内模拟 5 路流式输出 + 2,000 行 Diff 切换，观察内存与帧率 | 滚动保持 60fps，空载常驻内存 `< 250MB` |
