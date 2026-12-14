# event-stream Specification

## Purpose
归一化事件是前端唯一真相源：单调 `events.seq`、`after_seq` 重放、不耦合 ACP 原始报文。
## Requirements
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

### Requirement: 五态任务与断线续传

任务 SHALL 具备五种状态，事件按 `after_seq` 分批补齐（每批 200 条），再由 `sync.complete` 切换到实时推送；刷新、断网与 daemon 重启后 MUST 无丢事件、无重复渲染。

#### Scenario: 刷新后精确补齐

- **WHEN** 任务运行中刷新浏览器并带 `after_seq` 重连
- **THEN** 先补历史再切实时，界面不出现重复条目，最终 `seq` 与数据库一致

#### Scenario: daemon 重启后自动重新授权

- **WHEN** daemon 被强制终止并重启
- **THEN** 浏览器无需刷新即可取得新 Token 并继续接收事件

### Requirement: 孤儿 Worktree 对账

系统 SHALL 在重启后对账遗留 Worktree 与数据库记录，发现孤儿时给出可见结论。

#### Scenario: 数据库缺失记录

- **WHEN** 磁盘上存在未被数据库记录的受管 Worktree
- **THEN** 对账将其标为孤儿并给出处置建议，不静默删除

### Requirement: 多任务独立同步与退避重试

每个任务的事件同步 SHALL 相互独立；读取失败时 MUST 保留上次投影并按退避重试，审批提醒按请求去重。

#### Scenario: 单任务读取失败不影响其他任务

- **WHEN** 某任务事件读取失败
- **THEN** 该任务保留上次投影并退避重试，其余任务继续正常更新

