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

### Requirement: 流式分片合批与边界强制刷盘

自研内核在流式输出 `message.delta` 时，SHALL 在写入 SQLite 前按时间与字节双阈值（默认 `50ms` 或 `1024 bytes`）合批连续文本分片，并 MUST 在发起工具调用、turn 结束及发生中断/取消前同步强制刷盘，确保不修改 `events` 表结构且高频小分片场景无 `SQLITE_BUSY`、断线重连按 `events.seq` 补齐无重复无丢失。

#### Scenario: 500 个高频小分片合批写入无锁冲突

- **WHEN** 单轮流式输出连续产生 500 个小文本 chunk
- **THEN** 内核按阈值合批写入 `message.delta` 且零 `SQLITE_BUSY` 错误，按 `events.seq` 重放拼接后的完整文本与原始 500 个分片完全一致

#### Scenario: 边界强制刷盘不丢失尾部文本

- **WHEN** 缓冲区仍有未达阈值的文本分片时遇到 `tool_call`、turn 结束或 `interrupt`
- **THEN** 内核立即将缓冲文本刷盘为 `message.delta`，随后再写入工具调用或终止事件，顺序与内容严格完整

### Requirement: 内核中断与压缩事件前端最小消费

`apps/web` 的事件投影 SHALL 直接消费 `kernel.interrupt` 与 `kernel.compacted` 归一化事件，并 MUST 沿用既有无边框系统文本样式展示中断原因与压缩结果，不得新增视觉控件或产生同一次中断的双重重复提示。

#### Scenario: 重开已中断任务展示明确中断原因

- **WHEN** `apps/web` 通过 `events.seq` 投影包含 `kernel.interrupt` 或 `kernel.compacted` 的任务转录
- **THEN** 界面以既有无边框系统文本样式单次展示明确的中断原因或压缩提示，不新增额外面板或控件

### Requirement: 长会话事件分页加载与窗口渲染

桌面端事件读取 SHALL 按有界页返回（单页上限由核心钳制，调用方以末条 `seq` 为游标续读），打开长任务 MUST NOT 把整段历史一次过 IPC；前端 SHALL 逐页增量应用，并只挂载最近窗口内的转录行，更早的行由用户按需展开。行渲染 SHALL 使用稳定 key 与 memo，无新事件的刷新 MUST NOT 重渲染整段转录。

#### Scenario: 打开长会话

- **WHEN** 用户打开事件数超过单页上限的任务
- **THEN** 前端逐页拉取并增量应用，界面只挂载最近窗口的行，并提供展开更早行的入口

#### Scenario: 无新事件的刷新

- **WHEN** revision 刷新未带来游标之后的新事件
- **THEN** 转录状态保持不变，既有行不重渲染、不重挂载
