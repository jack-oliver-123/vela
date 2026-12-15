## MODIFIED Requirements

### Requirement: 受控本地工具

内核 SHALL 提供受控 `read_file`、`glob` 与 `grep`，越界路径 MUST 被拒绝，工具调用产生归一化事件。内核 SHALL 同时提供操作 Vela 自身的 `vela_*` 工具集，两类工具 MUST 在同一 `tools()` 注册表内声明、在同一分发点执行。

#### Scenario: 越界读取被拒

- **WHEN** 工具请求读取工作树之外的路径
- **THEN** 请求被拒绝并给出可见原因

#### Scenario: 两类工具共存于同一注册表

- **WHEN** 模型请求工具清单
- **THEN** 同时返回 4 个文件工具与 6 个 `vela_*` 工具，每个都有 name、description 与 inputSchema
