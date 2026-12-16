## 1. 流式输出合批与背压（`crates/vela-core`）

- [x] 1.1 在 `crates/vela-core/src/kernel.rs` 实现 `ChunkCoalescer`（`50ms` / `1024 bytes` 双阈值合批写入 `message.delta`，UTF-8 边界安全）
- [x] 1.2 在 `tool_call` 开始、turn 结束、以及 `interrupt` / `cancel` / 错误返回前同步强制 flush 缓冲分片，确保事件顺序与文本完整
- [x] 1.3 补充单测：单轮制造 500 个高频小 chunk，验证零 `SQLITE_BUSY`、合批生效、且按 `events.seq` 重放拼接后与原始 500 个分片逐字节一致（含断线重连补齐测试）

## 2. 系统提示词稳定性与 `append_dynamic`（`crates/vela-core`）

- [x] 2.1 在 `crates/vela-core/src/kernel.rs` 对 `mcp_call` 工具的 `servers` 枚举列表显式排序，消除配置顺序引起的非确定性
- [x] 2.2 将 `append_dynamic` 接入 `Turn::run`，使动态时间戳与任务态仅临时追加在发给模型的最新 `user` 消息尾部，不写入 SQLite 持久化的用户 `message.delta`
- [x] 2.3 补充确定性单测：同一仓库与工具集连续构造 `context_prefix` 逐字节一致（覆盖 `mcp_call` 乱序配置），且连续多轮对话中动态上下文不污染前缀与落库原文

## 3. 主动 `/compact` 水位线与两级交接摘要（`crates/vela-core`）

- [x] 3.1 扩展 `TurnBudget` 与配置读取，实现双水位线判定：配置模型窗口时按 `usable_window * 80%`（扣除输出预留与安全余量），未配置时按 `768 KiB` 请求体字节兜底，单 turn 最多自动压缩一次
- [x] 3.2 实现两级主动压缩策略：优先调用当前模型生成结构化交接摘要并落盘到 `kernel.compacted`（`mode: "summary"`、`summary` 字段），摘要失败/超时/超预算时优雅降级为纯游标截断（`mode: "truncate"`、`summary: null`）
- [x] 3.3 更新 `Turn::history`：在 `seq > MAX(kernel.compacted.seq)` 截断基础上，若存在交接 `summary`，将其作为历史消息首条 Append-Only 固定交接消息注入（绝不写入 `context_prefix`）
- [x] 3.4 补充单测：覆盖 token 水位触发、字节兜底触发、摘要成功接力保留先前决策、摘要失败优雅降级为纯截断，以及单 turn 防死循环保护

## 4. 语义化中断 `kernel.interrupt` 与重启恢复（`crates/vela-core`）

- [x] 4.1 在 `Core::interrupt` 与 `Core::open_with_probe` 崩溃恢复路径中写入 `kernel.interrupt` 归一化事件（含 `turnId`、`kind`: `user_stop` / `user_cancel` / `model_error` / `crash_reopen`、`reason`），确保任务退出 `WORKING` 回到可接收状态
- [x] 4.2 核验并补充单测：验证 `follow_up` FIFO + `dispatching` 交接未确认禁止重发语义，以及模型异常中断、用户停止与 `open_with_probe` 重启恢复后均写入正确 `kernel.interrupt`

## 5. 长任务 Token 曲线与 `cached_input` 观测（`crates/vela-core`）

- [x] 5.1 在 `crates/vela-core/src/kernel/model.rs` 兼容解析 `cached_input_tokens` 与 `cache_read_input_tokens`（及可选 `cache_creation_input_tokens`），保持 `cached <= input` 防双算校验
- [x] 5.2 在 `Core` 新增按 `task_id` 查询连续 turn `kernel.usage` 曲线与缓存命中率的只读接口，并将最近统计摘要接入 `/status` 内置命令
- [x] 5.3 补充单测：覆盖两种缓存字段解析、防双算校验，以及连续 20 个模拟 turn 下 `context_prefix` 逐字节一致且 `cached_input` 曲线完整可读

## 6. 前端最小事件消费（`apps/native`）

- [x] 6.1 在 `apps/native/src/ui.rs` 的 `Transcript::apply` 消费 `kernel.interrupt` 与 `kernel.compacted` 事件，沿用既有无边框系统文本样式展示清晰原因/压缩模式（不新增视觉控件，并与旧系统文本去重避免双行提示）
- [x] 6.2 补充无头单测：验证中断与重启恢复任务重新打开后，界面单次展示明确中断原因而非停滞在 `WORKING`

## 7. 回归验证与收口

- [x] 7.1 运行 `cargo +nightly fmt --all -- --check`、`cargo +nightly clippy --workspace --all-targets`、`cargo +nightly test --locked -p vela -p vela-core -p vela-native -- --test-threads=1` 与 `openspec validate v0-1-1008-agent-harness-hardening` 全绿
- [x] 7.2 更新 `docs/roadmap/v0.1.1008.md` 与验收记录，严格区分「自动化通过 / 本机实测通过 / 未验证」（真实 LLM 提供商 20 turn KV-Cache 曲线与 Windows 11 真机视觉恢复单独标明状态）
