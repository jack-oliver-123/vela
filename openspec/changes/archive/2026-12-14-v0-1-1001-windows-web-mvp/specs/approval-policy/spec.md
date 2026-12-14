## ADDED Requirements

### Requirement: 裁决结果显式透传规则名与原因

Policy Evaluator 返回 `Ask` 或 `Deny` 时，系统 SHALL 同步发出带命中规则名与原因的事件并呈现给用户，不得静默拦截。

#### Scenario: 拒绝时可见规则名

- **WHEN** 某次工具调用被规则拒绝
- **THEN** 界面显示命中的规则名与拒绝原因，任务不停留在运行态

#### Scenario: 待审批时可见规则名

- **WHEN** 某次工具调用命中 `Ask` 档规则
- **THEN** 出现审批卡，卡上显示规则名与原因

### Requirement: L3 全局禁令优先且硬拒绝

全局 `operator_policies` 的 L3 规则 SHALL 优先于任何会话授权，命中时直接拒绝且不提供允许入口。

#### Scenario: 全局禁令不可被会话授权覆盖

- **WHEN** 会话此前已允许同类操作，而该操作命中 L3 全局禁令
- **THEN** 操作被硬拒绝，界面不提供「允许」按钮

### Requirement: 审批响应只写会话授权

系统 SHALL 把审批响应写入 `session_grants`，且 `operator_policies` 与 `session_grants` MUST 物理分表；审批响应不得修改全局策略。

#### Scenario: 允许一次不改变全局策略

- **WHEN** 用户在审批卡上选择允许
- **THEN** 仅当前会话获得该次授权，`operator_policies` 内容保持不变
