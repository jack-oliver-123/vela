## 1. 依赖与二进制骨架

- [x] 1.1 在 `crates/vela-core/Cargo.toml` 固定 `rmcp` 到具体版本，并启用 stdio 所需 feature
- [x] 1.2 新增 `crates/vela-core/src/bin/vela-mcp.rs` 入口，默认不启动、只由外部显式拉起
- [x] 1.3 实现 `initialize` 能力协商，版本不兼容时明确报错

## 2. 只读服务器实现

- [x] 2.1 实现 `tools/list`，返回 6 个只读工具及 JSON Schema
- [x] 2.2 实现只读 SQLite 连接（`SQLITE_OPEN_READ_ONLY`），不调用 `Core::open`
- [x] 2.3 `tasks_list` / `task_get`：复用现有 SQL，默认省略路径、`includePaths` 可选
- [x] 2.4 `events_query`：默认 200 / 上限 500、`nextCursor`
- [x] 2.5 `diff_get`：真实 Git Diff，256 KiB 截断
- [x] 2.6 `verify_evidence`：复用 `evidence_index` 的授权校验
- [x] 2.7 `approvals_list`：复用 `pending_requests` 查询
- [x] 2.8 未注册工具返回标准 MCP 错误，不产生副作用

## 3. 审计与元数据

- [x] 3.1 每次 `tools/call` 写 `audit_logs`（调用方、工具名、目标、耗时）
- [x] 3.2 审计写入失败时工具调用返回错误，不静默返回数据
- [x] 3.3 无任务工具调用写 `mcp-server` 占位
- [x] 3.4 只读模式 `accepting_prompts` / `terminal_open` 返回 `null`

## 4. Skill 生成

- [x] 4.1 生成 `~/.vela/skills/vela/SKILL.md`，头部写 version / source / trust
- [x] 4.2 只列 6 个只读工具，不提未开放工具
- [x] 4.3 检测到非生成文件时拒绝覆盖并报错
- [x] 4.4 不写 `.agents/skills/` 或 `.claude/skills/`
- [x] 4.5 通过显式子命令触发生成，不在启动时自动写

## 5. 测试与验证

- [x] 5.1 单测：只读连接不触发 `native.lock` 冲突
- [x] 5.2 单测：6 个工具清单、分页、截断、待审项、审计占位
- [x] 5.3 单测：Skill 生成的覆盖保护与双目录不写入
- [x] 5.4 `cargo test -p vela-core` 通过
- [x] 5.5 `cargo clippy -p vela-core --all-targets -- -D warnings` 通过
- [x] 5.6 `openspec validate v0-1-1007-agent-tooling` 通过
