## Reuse check

检索词：`Zed agent new from summary handoff`、`Vibe Kanban existing session follow up`、`Emdash agent worktree handoff`。[Zed Agent Panel](https://zed.dev/docs/ai/agent-panel)提供从摘要开启新会话的思路；这里不给已有会话自动带入历史，不使用外部编辑器或模型功能。复用 Vela 的会话任务列表、现有 Radix Dialog 和 composer 组件，在 Windows WebView2 里无新增依赖。既有 Agent 发送行为仍由人工单独触发。

## Behavior

发送方必选同一项目、同一已连接环境内另一个可用会话。睡眠、归档和归档中的任务不能作为目标。交接框为空，不读取源聊天、日志、审批、环境变量或凭据；预览只显示用户刚输入的交接内容。应用时以目标草稿的版本作比较，目标已变化就要求重新预览。目标原草稿非空须显式选择追加，不提供覆盖；撤销仅对未编辑的放入操作恢复原草稿。

普通消息草稿和交接草稿按环境主目录、连接环境、项目及会话划分，只存当前窗口内存。普通消息发送失败保留草稿；仅对应的发送成功才清空未变化的版本。打开交接或编辑/取消不会产生写 IPC。目标跳转正常浏览会话的数据读取不改变状态或权限。
