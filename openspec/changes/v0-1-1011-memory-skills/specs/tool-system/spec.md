## ADDED Requirements

### Requirement: 13 项工具矩阵与内置命令

工具注册表 SHALL 声明并路由 13 项 Always 工具，其中 `skill_read` 与 `memory_suggest` 分别使用 `Skill` 与 `Memory` handler。`/skills` SHALL 返回排序后的技能状态，最多 100 项并附总数；`/memory` SHALL 报告两层状态，超限项附 `warnings`，且 MUST NOT 输出正文。

#### Scenario: 注册表与分发一致

- **WHEN** 探针测试枚举注册条目并逐项分发
- **THEN** 13 项工具全部可分发，原六项 `vela_*` 仍保持原 scope 与标记

#### Scenario: 超限记忆命令仍可用

- **WHEN** 个人索引超过 16 KiB 并执行 `/memory`、`/status` 或 `/compact`
- **THEN** `/memory` 报告超限与位置，其他命令仍正常完成

### Requirement: 工具结果预览脱敏

`skill_read` 与 `memory_suggest` 的 `tool.call` SHALL 只记已验证技能名或空值；`tool.result` MUST 只记状态与字节数，失败保留可读原因。原始正文 MUST NOT 出现在归一化事件预览中。

#### Scenario: 技能正文不进入事件

- **WHEN** 模型通过 `skill_read` 获取技能正文或支持文件
- **THEN** 工具回执含正文，但 `tool.result` 预览只含状态与字节数
