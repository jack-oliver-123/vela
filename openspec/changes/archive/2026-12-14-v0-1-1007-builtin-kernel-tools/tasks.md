## 1. 先验证 design D2 的否决结论

- [x] 1.1 写测试确认 `Core::prompt` 在内核 turn 内调用时因 `active` 检查失败（`prompt_locked` 的 `ensure!(!active.contains_key(task))`）
- [x] 1.2 写测试确认 `Core::commit` 在内核 turn 内调用时因 `commit_task` 的 `active` 检查失败
- [x] 1.3 若任一测试推翻 D2 结论，停止实现并回报，不自行改工具清单

## 2. 工具声明

- [x] 2.1 在 `kernel::tools()` 追加 `vela_tasks` / `vela_task` / `vela_events` / `vela_diff` / `vela_approvals` / `vela_create` 六个 `ToolSpec`
- [x] 2.2 每个 `ToolSpec` 的 description 写明作用域与只读/写入属性；`inputSchema` 含必填字段
- [x] 2.3 `vela_events` schema 含 `task`（必填）、`cursor`、`limit`；`vela_tasks` 含 `includePaths`

## 3. 工具分发

- [x] 3.1 在 `Turn::tool` 的 `match` 中新增六个分支，直调 `Core` 既有公开方法
- [x] 3.2 `vela_tasks` 默认省略绝对路径，`includePaths: true` 时包含
- [x] 3.3 `vela_events` 实现 `limit` 钳制（默认 200、上限 500）与 `nextCursor`
- [x] 3.4 `vela_diff` 实现 256 KiB 截断并返回 `truncated: true`
- [x] 3.5 `vela_approvals` 复用 `lib.rs:281` 的 EXCEPT 查询，只返回待审项
- [x] 3.6 `vela_create` 直调 `create_with_engine`，失败时透传引擎状态与原因

## 4. 测试

- [x] 4.1 测试工具清单包含 4 个文件工具与 6 个 `vela_*`，每个都有 name/description/schema
- [x] 4.2 测试 `vela_events` 的 `limit` 钳制与 `nextCursor` 正确性
- [x] 4.3 测试 `vela_diff` 超过 256 KiB 时标记 `truncated`
- [x] 4.4 测试 `vela_approvals` 不返回已决项
- [x] 4.5 测试工具调用写出 `tool.call` 与 `tool.result` 事件
- [x] 4.6 测试未注册的 `vela_trust` 返回未知工具错误

## 5. 验证

- [x] 5.1 `cargo test -p vela-core` 通过
- [x] 5.2 `cargo clippy -p vela-core --all-targets -- -D warnings` 通过
- [x] 5.3 `openspec validate v0-1-1007-builtin-kernel-tools` 通过
