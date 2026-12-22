## ADDED Requirements

### Requirement: 技能与候选事件的最小投影

前端 SHALL 只消费归一化事件，并按 `events.seq` 去重投影 `skill.activated`、`skill.feedback`、`memory.warning`、`memory.suggested` 与 `memory.resolved`。候选正文 MUST NOT 写入事件或摘要；界面查询候选为空时 MUST 移除待办，不得重放旧建议。

#### Scenario: 反馈只计一次

- **WHEN** 同一 `skill.feedback` 事件被重放或用户重复点击同一反馈
- **THEN** 界面只显示一次反馈状态，统计不重复累加

#### Scenario: 候选过期后隐藏

- **WHEN** 记忆关闭、候选已处理或 Core 重启后查询候选为空
- **THEN** 对应 `memory` 行消失，不重新请求确认

#### Scenario: 中断原因单次展示

- **WHEN** 投影包含 `skill_invalidated` 中断事件
- **THEN** 界面以无边框系统文本单次显示「技能 <name> 已失效」及原因，不重复提示
