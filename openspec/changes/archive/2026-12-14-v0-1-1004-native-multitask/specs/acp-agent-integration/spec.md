## ADDED Requirements

### Requirement: 引擎切换与恢复边界

同一任务 SHALL 可在自研内核与外部 ACP 引擎之间切换；原生会话恢复与历史回退 MUST 分开记录，回退时不得重复拼入当前请求。

#### Scenario: 恢复失败显式报错

- **WHEN** 外部引擎原生会话无法恢复
- **THEN** 界面明确报错并只恢复可见对话，不宣称已恢复引擎内部状态
