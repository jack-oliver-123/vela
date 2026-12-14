## ADDED Requirements

### Requirement: 归一化事件与单调序号

系统 SHALL 把 ACP 与核心状态变化归一化为内部事件，按单调递增的 `events.seq` 持久化到 SQLite。

#### Scenario: 事件序号单调递增

- **WHEN** 连续产生多条事件
- **THEN** 每条事件的 `seq` 严格大于前一条，且已落库

### Requirement: after_seq 最小重放

WebSocket 连接携带 `after_seq` 时，系统 SHALL 先重放 `seq > after_seq` 的未确认事件，再进入实时推送。

#### Scenario: 刷新浏览器后取回转录与挂起审批

- **WHEN** 浏览器带着 `after_seq` 重新连接
- **THEN** 先收到缺失事件，界面重建既有转录并显示挂起的审批

### Requirement: 前端只消费归一化事件

前端 SHALL 只消费归一化事件与 `events.seq`，不得直接耦合 ACP 原始报文。

#### Scenario: 前端不解析 ACP 报文

- **WHEN** 检查前端的状态更新入口
- **THEN** 只有归一化事件通道，不存在 ACP 原始报文的解析路径
