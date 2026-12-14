## ADDED Requirements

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
