## Why

左侧自研 AgentHarness（`Screen::Vela` / `vela-builtin`）虽已跑通流式输出、turn 循环、`context_prefix` 与手动 `/compact`，但缺少面向长任务的工程加固：高频小 chunk 逐条写 SQLite 存在写放大风险、缺少语义化 `kernel.interrupt` 事件、`context_prefix` 稳定性仅停留在规则层而无确定性测试、`TurnBudget` 尚无主动压缩水位线、且 `cached_input` 尚未兼容 Anthropic 缓存字段或暴露连续 turn 观测曲线。按 `ROADMAP.md` 与 `docs/roadmap/v0.1.1008.md`，`v0.1.1008` 专门完成这五项内核加固，使左侧自研内核可持续稳定跑长任务。

## What Changes

- **流式输出合批与背压**：在 `KernelWork` / `Turn` 写入层引入时间与字节双阈值合批（默认 `50ms` 或 `1024 bytes` flush 为一条 `message.delta`），并在 tool call 开始、turn 结束及 interrupt/cancel 前强制 flush；断线重连按 `events.seq` 补齐全量内容，无重复、无丢失，不改表结构。
- **自主循环与语义化中断**：保持 `follow_up` FIFO + `dispatching` 送达语义，禁止未确认交接时重发；在 `crates/vela-core` 正式新增 `kernel.interrupt` 归一化事件（含 `turnId`、`reason`、`kind`: `user_stop` / `user_cancel` / `model_error` / `crash_reopen`），并在异常中断与重启恢复时落库且让任务回到可接收状态。
- **系统提示词确定性与 `append_dynamic` 接入**：为 `context_prefix` 增加逐字节确定性单测，并对 `mcp_call` 工具的 `servers` 列表排序消除潜在非确定性；将 `append_dynamic` 接入 `Turn::run`，使动态时间戳与任务态仅临时追加在发给模型的最新 `user` 消息尾部，不污染落库用户原文。
- **主动 `/compact` 与两级交接摘要**：在 `TurnBudget` 引入双水位线——配置模型窗口时按 usable window（总窗口 − 输出预留 − 安全余量）的 `80%` 触发，未配置时按 `768 KiB`（1 MiB 请求体硬墙的 `75%`）兜底触发，单 turn 最多自动压缩一次；压缩优先调用当前模型生成结构化交接摘要并落盘到 `kernel.compacted` payload（后续作为压缩点后首条 Append-Only 固定交接消息注入，不污染 `context_prefix`），摘要失败或超预算时优雅降级为纯游标截断。
- **长任务 Token 与 `cached_input` 观测**：`model.rs` 同时兼容 `cached_input_tokens` 与 `cache_read_input_tokens`（严格校验 `cached <= input` 防双算）；`Core` 提供按 `task_id` 查询连续 turn token 曲线与 `cached_input` 命中率的只读接口，并将摘要接入 `/status` 内置命令。
- **前端最小语义渲染**：`apps/native` 的 `Transcript::apply` 直接消费 `kernel.interrupt` 与 `kernel.compacted`，沿用既有无边框系统文本样式展示中断原因与压缩结果，不新增任何视觉控件。

## Capabilities

### New Capabilities
- 无（全部变更落在既有能力基线扩展内）。

### Modified Capabilities
- `agent-kernel`: 扩展稳定上下文前缀确定性（含 `mcp_call` 排序与 `append_dynamic` 动态尾部追加）、主动 `/compact` 双水位线与两级摘要降级链、`kernel.interrupt` 语义事件，以及连续 turn token 与 `cached_input` 观测口径。
- `event-stream`: 扩展流式 `message.delta` 合批写入与关键边界强制 flush 行为，以及 `apps/native` 对 `kernel.interrupt` / `kernel.compacted` 归一化事件的只读消费。

## Impact

- **受影响代码**：
  - `crates/vela-core/src/kernel.rs`（chunk 合批缓冲、`append_dynamic` 接入、主动 `/compact` 两级摘要、`TurnBudget` 双水位线、`/status` 统计输出、确定性测试）
  - `crates/vela-core/src/kernel/model.rs`（`cache_read_input_tokens` 兼容、防双算校验、摘要调用支持）
  - `crates/vela-core/src/kernel/tests.rs`（chunk 合批与重连、前缀确定性、动态上下文隔离、主动压缩与工具上下文保留、中断隔离、usage 曲线回归测试）
  - `crates/vela-core/src/lib.rs`（`kernel.interrupt` 落库与重启恢复发射、按 `task_id` 查询连续 turn usage 曲线）
  - `crates/vela-core/src/jobs.rs`（`Work::batch_chunks` 能力声明，仅自研内核启用 chunk 合批）
  - `apps/native/src/ui.rs`（`Transcript::apply` 渲染 `kernel.interrupt` 与 `kernel.compacted`，沿用既有系统文本样式）
  - `apps/native/src/ui/headless.rs`（`kernel.interrupt` / `kernel.compacted` 无头投影与去重回归测试）
- **数据库与依赖**：零 SQLite schema 变更；零新增第三方 Rust crate 依赖。
- **兼容性**：不改动右侧 ACP 适配器链路、不改动 `operator_policies` / `session_grants` 权限分表，不改动历史事件格式兼容性。

## 未覆盖 / 未核验

- **不覆盖（边界外）**：不扩展工具注册表或新增内置命令（归 `v0.1.1009`）；不新增工具层审批门禁（归 `v0.1.1010`）；不改动记忆注入与 Skill 体系（归 `v0.1.1011`）；不新增任何前端面板、图表或新视觉元素（严格遵守 `DESIGN.md`）；不引入第三方 BPE 分词器（如 `tiktoken-rs`）。
- **本阶段未核验（待实现与实测后补齐）**：
  - 真实外部 LLM 提供商（OpenAI / Anthropic 等）连续 20 turn 长任务的真实 KV-Cache 命中曲线与真机桌面目视体验（自动化阶段以可控模拟模型验证确定性与水位线逻辑，真实模型体验单列为「未验证」直至实机补测）。
  - 异常断电/强制终止进程后重启打开 `apps/native` 的 Windows 11 真机视觉恢复确认（自动化阶段通过 `Core::open_with_probe` 恢复测试与无头测试覆盖）。
