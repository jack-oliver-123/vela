## Context

左侧自研 AgentHarness（`Screen::Vela` / `vela-builtin`，位于 `crates/vela-core/src/kernel.rs` 与 `kernel/model.rs`）已跑通基础对话循环、`follow_up` FIFO 队列、`context_prefix` 与手动 `/compact`，但面向 20+ turn 长任务存在五处结构性薄弱点：

1. **流式写放大**：`model.rs` 每读到一行 JSONL `chunk` 就直接调 `Core::agent_update` 触发一次 SQLite autocommit `INSERT INTO events` 与 `advance_session_event_cursor` 触发器；而 `apps/native` UI 本身每 `120ms` 轮询一次 `events.seq`。
2. **中断缺少语义事件**：`Core::interrupt` 与 `Core::open_with_probe` 仅发 `message.delta (role:"system")`，尚未定义 `kernel.interrupt` 事件，导致前端与审计无法与普通系统提示区分。
3. **前缀稳定性仅靠约定**：`context_prefix` 尚无确定性单测；`mcp_call` 的 `servers` enum 顺序直接取自 YAML 配置未排序；`append_dynamic` 仅存在于单测中而未接入 `Turn::run`。
4. **被动压缩且丢失决策**：`TurnBudget` 没有上下文水位线（仅靠 `model.rs` 的 `1 MiB` 硬墙报错），`/compact` 仅手动触发且只做游标截断、不保留决策摘要。
5. **缓存观测不完整**：`model.rs` 仅解析 `cached_input_tokens`，未兼容 Anthropic 的 `cache_read_input_tokens`；缺少按 `task_id` 读取连续 turn token 曲线与缓存命中率的只读查询入口。

## Goals / Non-Goals

### Goals
- 消除高频小 chunk 导致的 SQLite 写放大与 `SQLITE_BUSY` 风险，保证 500 小 chunk 流式输出与断线重连零丢失、零重复。
- 正式引入 `kernel.interrupt` 归一化事件并完善 `follow_up` 与崩溃重启恢复链路，使中断原因在 `apps/native` 清晰可见且不新增视觉控件。
- 将 `LESSONS.md L-03` 固化为 `context_prefix` 逐字节确定性单测，并通过 `append_dynamic` 隔离动态上下文。
- 在 `TurnBudget` 引入双水位线主动 `/compact` 与「模型摘要优先 + 失败降级纯截断」两级策略，确保压缩后长任务仍能接力且不破坏后续 KV-Cache。
- 补齐 `cached_input` 双字段兼容（防双算）与按 `task_id` 连续 turn 观测曲线（接入 `/status`）。
- 零 SQLite schema 变更、零新增第三方 Rust crate。

### Non-Goals
- 不改右侧 ACP 外部 Agent 链路（`Screen::Agents`）。
- 不改 `events` / `usage_ledger` / `operator_policies` / `session_grants` 表结构。
- 不做工具扩展与新内置命令（归 `v0.1.1009`）、不做工具层审批门禁（归 `v0.1.1010`）、不做记忆主动注入与 Skill（归 `v0.1.1011`）。
- 不新增任何 UI 面板、图表或新视觉元素（严守 `DESIGN.md`）。

## 复用检索

按 `AGENTS.md §3.6` 检索关键词：
- `site:github.com rust LLM agent harness streaming chunk batching OR context compaction OR turn budget crate`
- `site:github.com "codex" OR "rig" OR "goose" rust context compaction token budget cached_input_tokens`
- `site:github.com "0xPlaygrounds/rig" OR "openai/codex" OR "block/goose" license stars rust agent`
- `site:github.com "tiktoken-rs" OR "bpe-openai" OR "signalbreak-labs/ogham" rust token counter compaction license`

| 候选项目 | GitHub 链接 | 许可证 | 定位与活跃度 | 评估结论与不采用原因 |
| :--- | :--- | :--- | :--- | :--- |
| **`0xPlaygrounds/rig`**（~9.5k★） | https://github.com/0xPlaygrounds/rig | MIT | 定位为 Rust LLM 应用与 Agent 编排框架；社区活跃、持续维护，但迭代节奏与 API 变动较快。 | **不直接引入**。强依赖 `tokio` 异步运行时与自有 Agent loop，替换 `KernelWork` 会破坏 Vela 同步线程 + SQLite `events.seq` 单事件源、权限分表与 `model.rs` JSONL 测试替身边界。 |
| **`openai/codex`**（`codex-rs`） | https://github.com/openai/codex | Apache-2.0 | 定位为 OpenAI Codex CLI 与 Rust Agent 实现；官方持续高频维护，但仓库结构面向 Codex 产品自身。 | **吸收设计、不引 crate**。内部 workspace crate 未稳定发布到 crates.io 且强耦合 OpenAI Responses API；但其两项关键工程实践直接吸收进本设计：（1）以 **usable window（总窗口减输出预留与安全余量）** 计算压缩触发阈值，避免摘要请求自身撞上限；（2）严格将 `cached_input_tokens` 视为 `input_tokens` 子集防双算。 |
| **`block/goose`** | https://github.com/block/goose | Apache-2.0 | 定位为 Block 开源 AI Agent 应用；活跃维护、发布节奏稳定，但属于完整应用级 workspace。 | **不直接引入**。应用级 workspace，强耦合自有会话存储与协议，无法零侵入接入 Vela 的 `Core` 与 SQLite `events.seq`。 |
| **`signalbreak-labs/ogham`** | https://github.com/signalbreak-labs/ogham | Apache-2.0 | 定位为较新的社区压缩器项目；体量较小、维护历史较短，生态与长期活跃度仍在形成期。 | **吸收降级链思路、不引 crate**。自带 JSON/日志/diff 专用压缩器与独立 CCR 缓存后端，体量过重且社区较新；本版仅吸收其 `summarize → drop` 优雅降级链模式，落在本仓既有 `kernel.compacted` 游标机制上。 |
| **`zurawiki/tiktoken-rs`** | https://github.com/zurawiki/tiktoken-rs | MIT | 定位为 Rust 侧 tiktoken 分词封装；长期维护、使用面较广，但内置 BPE 词表资产体积较大。 | **暂不引入**。虽为纯计算库，但会向便携包引入数 MB BPE 词表资产，且仅精确匹配 OpenAI 系（对 Claude/Gemini 仍是估算）。本版优先依赖模型返回的真实 `input_tokens`，无实测值时以既有 `chars/4` 估算 + `768 KiB` 请求体字节兜底，保持零新增依赖。 |

**固定 SHA 说明**：本次复用检索的全部候选均未引入任何第三方 crate 或源码（零新增依赖），因此不存在需要写入 `Cargo.toml` / `Cargo.lock` 的依赖 SHA，固定提交 SHA 不适用。若后续版本决定引入上述任一项目，必须先按 `AGENTS.md §3.6` 固定到具体提交 SHA，并重新核验许可证、维护活跃度、Windows x64 支持及是否破坏 Vela 的同步线程、`events.seq` 与权限分表红线。

## Decisions

### 1. 流式 chunk 合批：时间 + 字节双阈值与边界强制 flush
- **决策**：在 `KernelWork` / `Turn` 写入层引入 `ChunkCoalescer`，默认阈值 `50ms` 或累计 `1024 bytes`（UTF-8 边界安全）触发一次 `Core::agent_update` 写入单条 `message.delta`。在以下关键边界**必须同步强制 flush**：
  1. 模型发起 `tool_call` 前；
  2. turn 正常结束（`done`）前；
  3. 发生 `interrupt` / `cancel` / 错误返回前。
- **替代方案**：
  - *逐 chunk 写库但包 SQLite 事务*：仍会产生 500 条 `events` 行与 500 次触发器，膨胀数据库与重放负载，故排除。
  - *对齐 UI `120ms` 轮询窗口*：虽行数更少，但会增大首字与短句延迟；`50ms / 1024 bytes` 在吞吐与首字延迟之间更平衡。

### 2. 主动 `/compact`：双水位线 + 两级摘要降级链
- **决策**：
  - **双水位线**：
    - 当配置了模型上下文窗口（例如 `VELA_MODEL_CONTEXT_TOKENS`，并扣除 `reserved_output` 与安全余量得到 `usable_window`）时，在单次模型调用前若估算或上轮实测 `input_tokens >= usable_window * 80%`，主动触发 `/compact`。
    - 当未配置模型窗口时，以即将发送的 JSON 请求体字节数达到 `768 KiB`（`1_048_576 * 75%`）作为兜底水位线，避免撞上 `1 MiB` 硬墙。
    - 每个 turn 最多自动压缩一次（防极端长单条消息死循环）。
  - **两级降级链**：
    1. 优先调用当前模型生成结构化交接摘要（限定简短输出、包含「已完成决策 / 当前状态 / 待续动作」），写入 `kernel.compacted` 事件 payload 的 `summary` 字段（`mode: "summary"`）。
    2. 若摘要调用失败、超时、被取消或触发成本预算上限，则记录降级原因并降级为纯游标截断（`mode: "truncate"`，`summary: null`），依靠每轮重读的 `AGENTS.md` 与 `vela_tasks` 接力，绝不中断主任务。
- **替代方案**：
  - *仅纯截断*：无法满足「主动压缩后模型仍能引用先前决策」验收口径。
  - *强依赖摘要（失败报错）*：会在高负载或临近预算上限时把长任务直接卡死。

### 3. KV-Cache 稳定前缀与 `append_dynamic` 隔离协议
- **决策**：
  - `context_prefix` 严格固定为 3 条 `system` 消息（角色提示 + 按 `name` 排序的工具 Schema + `AGENTS.md`），同时将 `mcp_call` 工具的 `servers` enum 显式排序，并以单测断言两次调用逐字节一致。
  - 压缩产出的 `summary` **绝不写入 `context_prefix`**；在 `Turn::history` 读取 `seq > MAX(kernel.compacted.seq)` 时，若该条 `kernel.compacted` 带有 `summary`，将其作为历史消息列表的首条固定交接消息（Append-Only，在下次压缩前逐字节不变）。
  - 动态上下文（时间戳、任务状态/分支摘要）通过 `append_dynamic` **仅在发送给模型的请求体中临时追加到最新一条 `user` 消息尾部**，不写入 `events` 的用户原始 `message.delta`。
- **替代方案**：将摘要或动态状态拼进 `system` 消息会每次打穿 KV-Cache，违反 `L-03`。

### 4. `kernel.interrupt` 事件与前端最小消费
- **决策**：
  - 在 `Core::interrupt` 与 `Core::open_with_probe` 崩溃恢复路径中，正式写入 `kernel.interrupt` 事件，payload 包含 `turnId`（可空）、`kind`（`user_stop` | `user_cancel` | `model_error` | `crash_reopen`）与 `reason`。
  - 为避免重复渲染与破坏既有兼容，`apps/native` 的 `Transcript::apply` 直接消费 `kernel.interrupt` 与 `kernel.compacted`，使用既有无边框系统文本样式显示清晰原因/压缩模式（不新增任何 UI 控件）；对于同时存在旧系统文本事件的场景按事件语义去重，避免同一中断展示两行重复提示。

### 5. Token 与 `cached_input` 观测口径
- **决策**：
  - `model.rs` 解析 `usage` 时，优先读 `cached_input_tokens`，缺省时回退读 `cache_read_input_tokens`；可选透传 `cache_creation_input_tokens` 至 `kernel.usage` payload；保持 `cached <= input` 校验防止双算。
  - 在 `Core` 新增 `kernel_usage_series(task_id)` 只读方法，按 `events.seq` 顺序返回每轮 `turnId / input / cached / output / cacheHitRatio`；`/status` 内置命令追加展示最近轮次 token 与缓存命中率摘要。

## Risks / Trade-offs

- **[Chunk 合批引入极短尾延迟] → Mitigation**：设置 `50ms` 上限且在 tool call、turn 结束、interrupt/cancel 边界同步强制 flush，UI 轮询本身为 `120ms`，用户侧无感且零丢数据。
- **[自动压缩摘要调用本身耗尽最后一点上下文或预算] → Mitigation**：按 usable window 的 `80%`（及 `768 KiB` 字节兜底）提前留出摘要空间；摘要调用失败或触发预算上限时无条件降级为 `mode: "truncate"`，不阻断主循环。
- **[`kernel.interrupt` 与旧 `message.delta (role:"system")` 在界面上出现双行重复提示] → Mitigation**：在 `Core::interrupt` / 恢复路径中统一中断语义输出，并在 `Transcript::apply` 与无头单测中验证单次中断仅渲染一条清晰原因。
- **[真实 LLM Provider 的缓存命中依赖服务端最小前缀长度与 TTL] → Mitigation**：自动化测试验证请求体字节确定性与 `cached_input` 曲线采集；真实模型连续 20 turn KV-Cache 表现明确归类为「待实机验证」，不以 Mock 替代。

## Migration Plan

- 零数据库迁移（`001_init.sql` 不变）；新增事件种类 `kernel.interrupt` 与 `kernel.compacted` 扩展字段均向后兼容，旧版本或未升级读取方自动忽略未知事件/字段。
- 回滚策略：单个 PR 级回退即可恢复原状，不影响已落盘的历史 `native.db` 数据。
