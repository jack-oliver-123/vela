## ADDED Requirements

### Requirement: 技能与记忆工具的授权前提

`skill_read` SHALL 仅读取本轮披露且完成信任与清单复核的技能正文或授权资源。`memory_suggest` MUST 仅在开启记忆的内置模型轮次创建候选。命中 `Ask`/`Deny` 策略时 MUST 走审批，Allow 与会话授权 MUST NOT 跳过授权前提；两项工具均计入单轮 8 次上限。

#### Scenario: 禁用隐式调用后拒绝读取

- **WHEN** 技能设置 `disable-model-invocation:true`，模型调用无 path 的 `skill_read`
- **THEN** 工具返回「仅支持显式调用」，不产生激活事件；显式 `/skill:` 仍可读取正文

#### Scenario: 第九次调用被拒绝

- **WHEN** 模型在同一轮第九次调用 `skill_read` 或 `memory_suggest`
- **THEN** 内核以「达到单轮工具调用上限」中断，不执行第九次工具

#### Scenario: 策略禁止不产生候选

- **WHEN** `kernel:memory_suggest` 命中 Deny 策略
- **THEN** 返回审批拒绝原因，不写 `memory.suggested` 或候选正文
