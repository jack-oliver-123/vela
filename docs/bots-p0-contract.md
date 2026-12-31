# Vela Bots P0 技术契约

面向并行实现的最小可交付契约。工作分支 `research-open-source-ide-bots`，基线 `8a0b45b`。只覆盖 P0，按缺口开 Issue，不预排版本号。产品依据见 [bots-product-design.md](bots-product-design.md)，交互方向为原型 A+B 融合（侧栏常驻 Bots 分组 + 输入框 `@` 选择）。

## 范围

做：持久 Bot 身份、Bot × 项目私有私聊（Git 与非 Git 均可用）、Bot 独立 Markdown 记忆、侧栏 Bots 分组、输入框 `@` 显式选择与成员头像快捷选择、Bot 设置弹窗、单 Bot 委派创建独立任务。

不做：房间、定时与主动巡检、Bot 间互派、委派结果自动回灌主模型、外部消息渠道、跨项目上下文共享。接口预留 `bot_id` 与 `bot_tasks` 关联即可。

## 1. 数据与迁移

`crates/vela-core/sql/001_init.sql` 每次 `Core::open_with_probe` 都以 `include_str!` 执行，追加幂等表：

```sql
CREATE TABLE IF NOT EXISTS bots (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  role TEXT NOT NULL DEFAULT '',
  model TEXT,
  permission TEXT NOT NULL DEFAULT 'ask' CHECK (permission IN ('discuss', 'ask')),
  enabled INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS bot_tasks (
  bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  repo_id TEXT NOT NULL REFERENCES repositories(id),
  created_at INTEGER NOT NULL,
  PRIMARY KEY (bot_id, task_id)
);
CREATE INDEX IF NOT EXISTS idx_bot_tasks_bot_repo ON bot_tasks(bot_id, repo_id);
```

不修改 `tasks` 表列，避免扩大半径；Bot 与任务关联由 `bot_tasks` 承载，前端通过 `Snapshot.botTasks` 映射。

## 2. Core 类型与操作

`crates/vela-core/src/lib.rs` 新增：

```rust
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Bot {
    pub id: String, pub name: String, pub role: String,
    pub model: Option<String>, pub permission: String,
    pub enabled: bool, pub created_at: i64, pub updated_at: i64,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BotTask {
    pub bot_id: String, pub task_id: String, pub repo_id: String,
}
```

新增 `crates/vela-core/src/bots.rs` 实现 `Core` 方法（均通过 `self.db()?` 与 `self.changed()`，写入后刷新 revision）：

- `bots(&self) -> Result<Vec<Bot>>`
- `bot_create(&self, name: &str, role: &str, model: Option<&str>, permission: &str) -> Result<Bot>` — 名称 trim 后 1–40 字符且全局唯一；`permission` 仅 `discuss` / `ask`；`model` 仅作为偏好存储，不绕过引擎校验。
- `bot_update(&self, id: &str, name: &str, role: &str, model: Option<&str>, permission: &str, enabled: bool) -> Result<Bot>` — 同唯一性校验；停用 Bot 不删除历史任务与记忆。
- `bot_delete(&self, id: &str) -> Result<()>` — 删除 Bot 与 `bot_tasks` 映射，不删除已有任务与磁盘记忆文件（避免误删用户数据）。
- `bot_chat(&self, bot_id: &str, repo: &str) -> Result<String>` — 要求 Bot 已启用。复用 `session_workspace` 与 `create_with_engine_locked`：若 `repo` 为已登记的独立会话目录则用它；否则以 `repo` 为工作目录且 `managed = repo.is_git`。创建成功后写 `bot_tasks` 并 `append` 一条 `bot.session` 事件（仅含 botId、taskId、repoId），返回 task id。若该 Bot 在该 repo 已有未归档的私聊任务，直接返回其 id，避免重复建任务。
- `bot_tasks(&self) -> Result<Vec<BotTask>>`
- `bot_memory_status(&self, bot_id: &str, repo: &str) -> Result<MemoryStatus>`、`bot_memory`、`bot_save_memory`：委托 `personal.rs` 的新 bot 作用域，路径 `bots/<botId>/projects/<repoId>/memory/INDEX.md`；默认不注入，需用户显式开启并确认写入。

`crates/vela-core/src/operations.rs` 在 `remote { ... }` 新增 `bots` 组，由 `bridge_operations!` 自动生成 `Endpoint` 与 WSL 分发：

```rust
bots {
    [vela_bots] bots() -> Vec<$crate::Bot>;
    [vela_bot_tasks] bot_tasks() -> Vec<$crate::BotTask>;
    [vela_bot_create] bot_create(name: &str => String; borrow, role: &str => String; borrow, model: Option<&str> => Option<String>; as_deref, permission: &str => String; borrow) -> $crate::Bot;
    [vela_bot_update] bot_update(id: &str => String; borrow, name: &str => String; borrow, role: &str => String; borrow, model: Option<&str> => Option<String>; as_deref, permission: &str => String; borrow, enabled: bool => bool) -> $crate::Bot;
    [vela_bot_delete] bot_delete(id: &str => String; borrow) -> ();
    [vela_bot_chat] bot_chat(bot_id: &str => String; borrow, repo: &str => String; borrow) -> String;
    [vela_bot_memory_status] bot_memory_status(bot_id: &str => String; borrow, repo: &str => String; borrow) -> $crate::MemoryStatus;
    [vela_bot_memory] bot_memory(bot_id: &str => String; borrow, repo: &str => String; borrow) -> String;
    [vela_bot_save_memory] bot_save_memory(bot_id: &str => String; borrow, repo: &str => String; borrow, expected: &str => String; borrow, content: &str => String; borrow) -> ();
}
```

`xtask check-ipc-contract` 会核对 catalog、`apps/desktop/src/commands.rs` 与前端 `invoke` 命令名及 camelCase 参数；新增命令无需修改保留名单。前端每个新命令都必须在 `api.ts` 实际调用或列入保留名单。

## 3. Snapshot 扩展

`apps/desktop/src/commands.rs` 的 `Snapshot` 增加 `bots: Vec<Bot>`、`bot_tasks: Vec<BotTask>`，`vela_snapshot` 同步调用 `endpoint.bots()?` 与 `endpoint.bot_tasks()?`。`apps/web/src/lib/types.ts` 同步增加 `Bot`、`BotTask` 与 `Snapshot` 字段。

## 4. 记忆隔离

`personal.rs` 现有 `memory_location` 仅支持 `memory/INDEX.md` 与 `projects/{repo}/memory/INDEX.md`。新增 bot 作用域读取函数，输入 `bot_id`、`repo_id`，路径严格经 `workspace::safe_path` 与 `bots/<id>` id 校验（仅字母数字 `- _`）。Bot 记忆默认不注入主会话与别的 Bot；Bot 任务的 `memory_context` 仅在启用时读取自身 `bots/<id>/projects/<repo>/memory/INDEX.md`，不回退到个人共享记忆。写入沿用 `MemorySave` 与 `memory_candidate` 的用户确认语义，16 KiB 上限不变。

## 5. 权限与红线

- `operator_policies` 全局 Deny 与 `session_grants` 会话临时放行物理分表保持不变；Bot 操作不提供任何写策略接口，不能自批。
- `bot_chat` 不绕过仓库信任门禁，未信任仓库的 `.vela.yaml` / hooks / 第三方 `SKILL.md` 仍冻结。
- 所有子进程与 JSON-RPC stdio 强制 UTF-8；受管 worktree 仍落 `<数据目录>\wt\<short-id>`，稳定版与尝鲜版隔离。
- 界面只消费归一化事件与 `Snapshot`，不直接耦合 ACP 报文。

## 6. 前端改动点

- `apps/web/src/lib/types.ts`：新增 `Bot`、`BotTask`，`Snapshot` 增 `bots` / `bot_tasks`。
- `apps/web/src/lib/api.ts`：新增 `bots`、`botCreate`、`botUpdate`、`botDelete`、`botChat`、`botMemoryStatus`、`botMemory`、`botSaveMemory`。
- `apps/web/src/components/Sidebar.tsx`：在 Vela 视图项目列表前增加可折叠 Bots 分组（常驻，列出 Bot、状态与未读，`+` 创建 Bot）；保留 Agents 状态视图不改语义。
- `apps/web/src/components/ChatView.tsx`：输入框 `@` 选择 Bot 与紧凑成员头像条（显式选择才产生委派目标），发送前分流到 `botChat` + `prompt`，不落入当前任务的 steer/queue；中文 IME 组合期间不抢 Enter/方向键/Esc。
- `apps/web/src/components/BotSettingsDialog.tsx`（新增）：创建/编辑 Bot，名称唯一校验、角色指令、模型偏好、权限、暂停、按项目编辑记忆与清空；沿用 `apps/web/src/index.css` 令牌与 shadcn/ui 风格；参考 `apps/web/bots-prototype/settings.js` 的文案与布局。
- 点击侧栏 Bot 时按当前 `repo` 调用 `botChat` 打开或创建私聊任务，不强制切换用户当前视图与草稿；后台创建失败必须显示错误，不静默忽略。

## 7. 验证清单

按 `AGENTS.md` 第 2 节执行（避免并发跑多个 cargo release 构建）：

1. `cargo +nightly fmt --all -- --check`
2. `cargo +nightly clippy --release --locked --workspace --all-targets -- -D warnings`
3. 先 `cargo +nightly build --release --locked -p vela-native` 与 `cargo +nightly build --release --locked -p vela-core --features test-fixture --bin vela-test-model`，再 `cargo +nightly test --release --locked -p vela-desktop -p vela-core -p vela-native -- --test-threads=1`
4. `pnpm --dir apps/web typecheck && pnpm --dir apps/web test && pnpm --dir apps/web build`
5. `cargo run --locked -p xtask -- check-versions`、`check-ipc-contract`、`check-workflow-pins`、`check-release-workflow`、`check-verify-config`

新增单元测试至少覆盖：Bot 重名拒绝、停用后 `bot_chat` 拒绝、同一 Bot × repo 复用私聊任务、删除 Bot 保留历史任务、Bot 记忆路径隔离与 16 KiB 上限、全局 Deny 优先于 Bot 权限模式。前端至少覆盖 `@` 显式选择与 IME 不抢键。
