# Vela V0.1 详细设计说明书（Detailed Design Specification）

**文档版本**：V0.1-DD

**上游基线**：`vela-v0.1-prd.md`、`ARCHITECTURE.md`、`DESIGN.md`、`AGENTS.md`

**适用范围**：V0.1 Windows 优先闭环（Web 浏览器 + Windows 11 Tauri 2 桌面端 + Windows Native / WSL 双环境 `velad`）

## 1. 总体进程拓扑与启动保活设计

### 1.1 运行时进程模型

Vela 将“界面呈现”与“长时任务运行时”物理隔离，存在三类独立进程：

1. **桌面壳 / 浏览器客户端（`apps/desktop` / `apps/web`）**：无状态 UI 进程，可随时关闭或刷新，不持有任何 Agent 子进程或文件句柄。

2. **宿主机守护进程（Windows `velad`）**：单实例常驻后台，仅绑定 `127.0.0.1:<port>`（默认 `47810`，冲突时自动探测递增并写入运行时锁文件）。

3. **WSL 同源守护进程（WSL `velad`，按需拉起）**：当用户切换到某个 WSL 发行版时，由宿主机 `velad` 或 `vela` CLI 通过 `wsl.exe -d <distro>` 在 WSL 原生文件系统内启动同源 `velad`（绑定 `127.0.0.1:<wsl_port>`），依赖 WSL2 自动 localhost 端口转发，前端透明直连，**彻底避免跨 `/mnt/c` 与 `\\wsl$` 读写仓库**。

### 1.2 单实例防双开与健康守护

* **锁文件契约**：`velad` 启动时以原子方式写入 `%USERPROFILE%\.vela\velad.lock.json`（含 `pid`、`port`、`token`、`startedAt`、`version`）。

  * 启动前先探测已有锁文件中的 `pid` 是否存活且 `GET /api/v1/health` 返回 `200`；若存活则直接复用并退出，若为僵尸锁文件则覆写接管。

* **本地鉴权防护**：虽然仅监听 `127.0.0.1`，但为防止浏览器恶意网页跨站访问本地守护进程，`velad` 启动时生成 32 字节随机 `authToken` 写入锁文件（权限仅当前用户可读）；所有 REST 与 WebSocket 请求必须携带 `X-Vela-Token` 或握手 Token，并严格校验 `Origin` 白名单（`tauri://localhost`、`http://127.0.0.1:*`、`http://localhost:*`）。

* **Tauri 2 保活逻辑**：桌面端启动时先检查 `velad` 健康接口，未就绪则以分离后台进程（`CREATE_NO_WINDOW | DETACHED_PROCESS`）拉起 `velad` 并轮询至就绪（目标 `< 1s`）；用户点右上角 `×` 时最小化至系统托盘，仅在托盘显式点“完全退出”时询问是否保持后台任务运行。

## 2. SQLite 数据库详细设计（WAL 模式）

数据库路径：`%USERPROFILE%\.vela\vela.db`（WSL 环境对应 `~/.vela/vela.db`）。初始化强制执行：
`PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;`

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

### 3.2 WebSocket 增量事件流（`GET /ws?after_seq=<n>&task_id=<optional>`）

* **续传契约**：客户端连上后先同步补发 `events WHERE seq > after_seq ORDER BY seq ASC`（分批每帧最多 200 条），补齐完毕后发送 `{ "type": "sync.complete", "latest_seq": N }`，再切入实时推送。

* **心跳契约**：每 `15s` 发送 `ping/pong`，连续 2 次超时由前端自动指数退避重连（`500ms → 1s → 2s → 5s`）。

* **9 类标准归一化内部事件**：

  1. `message.delta`：`{ role, chunk, turnId }`（流式文本增量）

  2. `tool.call`：`{ callId, name, summaryLabel, argsPreview }`（用于渲染无边框灰字折叠行）

  3. `tool.result`：`{ callId, status, durationMs, truncated, outputPreview }`

  4. `permission.request`：`{ reqId, riskLevel, ruleName, target, reason, allowSessionOption }`

  5. `permission.decision`：`{ reqId, decision, note, decidedBy }`

  6. `elicitation.request`：`{ reqId, prompt, schema, multiSelect }`

  7. `verify.result`：`{ tier, stepName, status, durationMs, logTail, artifactPaths[] }`

  8. `checkpoint.created`：`{ checkpointId, turnIndex, gitRef, summary }`

  9. `task.state_changed`：`{ prevState, nextState, reason }`

## 4. 工作区隔离引擎详设（`packages/worktree-win`）

### 4.1 Worktree 创建与双轨初始化时序

1. 生成 8 位短 ID（如 `a1b2c3d4`），目标路径固定为 `%USERPROFILE%\.vela\wt\<id>`（确保绝对路径 `< 60` 字符，彻底规避 Windows 260 字符上限）。

2. 异步执行 `git fetch origin`（失败不阻断离线创建）→ `git worktree add -b vela/<slug>-<id> <worktree_path> <base_ref>`。

3. 解析 `.vela.yaml` + `.vela.local.yaml`：

   * **`sharedDirectories`**：在 Windows 下调用 `fs.symlinkSync(src, dest, 'junction')`（无需管理员权限），在 WSL 下建标准 symlink；若目标跨盘符或失败则降级为异步拷贝并写告警日志。强校验禁止路径匹配 `**/target` 或 `**/build`。

   * **`copyFiles`**：按白名单逐文件拷贝至新 Worktree 对应相对路径。

4. **槽位端口探测**：在 SQLite 事务内获取最小未占用正整数 `slot`；对 `.vela.yaml` 中每个端口项从 `base + slot` 起执行 `net.createServer().listen(port, '127.0.0.1')` 探测，冲突则顺延 `+10` 直到空闲，写入 `tasks.ports_json` 并拼装进程环境变量。

### 4.2 Windows 进程树绑定与防 `EBUSY` 销毁

* **进程树绑定**：在 Windows 下通过原生轻量封装（Node N-API 或 Tauri/Rust 辅助二进制）创建带 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 标志的 **Windows Job Object**，每个 Worktree 对应一个独立 Job 句柄，所有由该任务派生的验收脚本、Dev Server 与外部 ACP 子进程全部加入该 Job。

* **安全销毁序列**：

  1. 停止文件监听器（`chokidar` / `ReadDirectoryChangesW`）。

  2. 调用 `TerminateJobObject` 一次性终止整棵进程树（包括 `mvn` 衍生的 `java.exe` 与 `pnpm` 衍生的 `node.exe`）。

  3. 轮询等待 `200ms–1500ms` 确认句柄释放后执行 `git worktree remove`；若存在未提交改动，必须经前端二次确认才传 `--force`。

  4. 释放 SQLite 槽位 `slot = NULL`，执行 `lifecycle.teardown`（如清理 `DB_SCHEMA`）。

### 4.3 三态合并 Diff 与隐藏 Checkpoint 原理

* **三态合并 Diff**：不依赖 `git diff` 单一视图，而是组合 `git diff <base_ref>`（含已提交 + 已暂存 + 未暂存）与 `git ls-files --others --exclude-standard`（新增未追踪文件），按文件计算新增/删除行数并支持单文件懒加载，超过 2,000 行的文件返回 `truncated: true` 保护前端 60fps。

* **隐藏 Checkpoint**：每轮 `session/prompt` 前，使用临时独立索引文件 `GIT_INDEX_FILE=<tmp>` 执行 `git add -A` → `git write-tree` → `git commit-tree` → `git update-ref refs/vela/checkpoints/<task_id>/<turn> <oid>`。**完全不污染用户工作区暂存区与提交历史**；回滚时执行 `git read-tree --reset -u <oid>` 并清理多余未追踪文件，同时将 `sessions.last_event_seq` 标记软回退。

## 5. ACP v1/v2 统一编排与安全策略引擎详设

### 5.1 统一 `AgentAdapter` 接口边界

无论底层是同进程自研 `vela-agent` 还是外部子进程 ACP Agent，`velad` 只通过单一抽象接口驱动：

* `start(cwd, env, mcpServers, systemPrompt)`

* `resume(externalSessionId, cwd, mcpServers, systemPrompt, additionalDirectories)`（强制重传，彻底修复部分 ACP 实现 `session/load` 丢上下文的缺陷）

* `sendPrompt(contentBlocks)` / `cancel()` / `respondPermission(reqId, decision)` / `respondElicitation(reqId, answers)`

* 通过 `initialize` 返回的 `protocolVersion` 与 `capabilities` 自动分流 v1/v2 报文差异，向下屏蔽协议细节，向上只发 9 类归一化内部事件。

### 5.2 Policy Evaluator 裁决流水线（防篡改 & 反静默）

当任意引擎请求执行工具或外部 ACP 触发 `session/request_permission` 时，严格按以下 4 步顺序裁决：

1. **L3 硬红线优先匹配（`operator_policies`）**：命中任何 `Deny` 规则（如路径越界到 Worktree 外、读取 `~/.ssh`、`git push --force`、修改 `.git/config`）→ 立即返回 `Deny`，并**强制写入带规则名与原因的事件推至前端**，严禁跳过。

2. **任务执行档位检查（`sandbox_tier`）**：若任务处于 `readOnly` 档位且操作属于写文件/执行修改类命令 → 直接拦截并提示用户切换至 `workspaceWrite`。

3. **L0 自动放行 & L1 会话授权检查（`session_grants`）**：L0 只读操作自动 `Allow`；L1 本地可逆操作先查 `session_grants`，命中则自动 `Allow` 并在写操作前确保已有当前轮 Checkpoint。

4. **挂起审批（`NEEDS_YOU`）**：未命中自动放行的 L1/L2 操作，将任务状态原子流转为 `NEEDS_YOU`，写入 `permission.request` 事件并触发 Windows Toast；挂起请求持有 Promise 等待前端 `/decide` 回调（支持用户点击“本会话放行同类”时仅向 `session_grants` 插入 L1 规则，**绝不触碰 `operator_policies`**）。

## 6. 自研 Vela Agent 内核详设（`packages/vela-agent`）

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

### 7.1 Pinia Store 职责切分

* `useRuntimeStore`：管理当前连接环境（`Windows 本地` / `WSL:<distro>`）、WebSocket 连接态（`connected / reconnecting`）、全局 `last_seq` 与 `velad` 健康状态。

* `useWorkspaceStore`：管理已注册仓库列表、五态任务列表、待审批总数角标（驱动双段胶囊 `Agents` 琥珀角标与 Windows 任务栏角标）。

* `useSessionStore`：按 `taskId` 缓存归一化事件流，聚合连续 `message.delta` 与配对 `tool.call + tool.result` 为轻量渲染项（RenderItem），绝不把原始高频 JSON 帧直接塞进 Vue 响应式深代理（使用 `shallowRef`）。

* `useReviewStore`：管理当前任务的合并 Diff 文件树、行级批注暂存队列（`draftComments[]`）、`Verify` 日志与证据截图列表。

### 7.2 60fps 流式渲染与交互保障

* **帧级批合并**：WebSocket 收到高频 `message.delta` 时写入内存缓冲队列，通过 `requestAnimationFrame`（约 `16ms`）每帧批量 flush 一次到 `shallowRef` 数组，避免 5 个并发 Agent 触发每秒数百次 DOM 重排。

* **虚拟滚动与智能吸附**：`TranscriptStream` 使用 `TanStack Virtual` 动态测量行高；维护 `isPinnedToBottom` 状态，流式新增时仅当 `isPinnedToBottom === true` 才滚动到底部，用户一旦向上滚轮超过 `24px` 立即解除吸附并浮出“回到底部”胶囊。

* **行级批注打包格式**：点击底部深炭黑悬浮胶囊时，按统一 Markdown 结构打包所有暂存批注（`文件路径 + 行号范围 + 原始代码片段 + 修改要求`）并作为单条 `prompt` 发给对应 Agent，提交后清空暂存队列。

## 8. V0.1 关键技术风险与 M1 前必做 PoC 清单

在正式铺开业务代码前，建议用 1–2 天完成以下 5 个极小 PoC（均可在独立临时脚本验证），提前排掉 90% 的 Windows 平台雷：

| 序号 | 风险点 | PoC 验证动作 | 通过标准 | 
| ----- | ----- | ----- | ----- | 
| **PoC-1** | Windows 进程树强杀防 `EBUSY` | 在 Job Object 内起一个 Maven/Vite 子进程链，调用 `TerminateJobObject` 后立刻删目录 | 子孙进程 `java.exe` / `node.exe` 全部退出，删除目录 0 次 `EBUSY` | 
| **PoC-2** | Junction 共享 `node_modules` 兼容性 | 对真实 Vue 3 + Vite 项目建 Directory Junction 共享 `node_modules` 并启动 `pnpm dev` + `pnpm typecheck` | Vite HMR 与 TypeScript 路径解析无报错、无重复实例化冲突 | 
| **PoC-3** | 真实 ACP 子进程双工通信 | 用 `@agentclientprotocol/sdk` 在 Windows 下拉起 1 个真实 ACP Agent（如 Gemini CLI / Claude Agent）跑 `initialize → session/new → prompt → permission` | 全链路 UTF-8 无乱码，审批回调与中断正常 | 
| **PoC-4** | SQLite WAL 高并发事件写入 | 模拟 5 个任务同时以 `50 events/s` 写入 `events` 表，同时并发执行 `after_seq` 查询 | 0 次 `SQLITE_BUSY`，单次写入延迟 `< 5ms` | 
| **PoC-5** | WebView2 并发流式 60fps | Tauri 2 窗口内模拟 5 路流式输出 + 2,000 行 Diff 切换，观察内存与帧率 | 滚动保持 60fps，空载常驻内存 `< 250MB` | 
