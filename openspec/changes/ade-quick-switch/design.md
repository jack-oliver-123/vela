## Reuse check

检索关键词：`stablyai/orca quick switch project worktree command palette`、`zed command palette project switcher`、`Radix dialog cmdk shadcn command palette`。

- [Zed 命令面板](https://zed.dev/docs/command-palette)与[查找和导航](https://zed.dev/docs/finding-navigating)说明用窗口内入口集中操作、用搜索定位目标。它是完整编辑器能力，不能作为 Vela 组件引入；这里只参考交互意图。
- Vela 已用 Radix Dialog（已锁定版本）和共享 `taskNavigation`。复用现有焦点陷阱、弹窗样式和 Unicode 查询语义；结果少量映射为可访问列表，不引入全局命令注册表、搜索库或新运行时。
- 浏览器事件处理仅限桌面窗口内 DOM，不注册 OS 级热键，未声称支持窗口失焦时调用。Windows 真机需单独验证 WebView2 键盘事件分派。

## Behavior

快捷键只在无弹窗、不忙、无输入法组合、不聚焦编辑控件或待审批对话区时生效。侧栏有独立入口。结果以当前真实任务、项目及状态为数据源；选中状态后只展示该状态的会话。Enter 使用现有会话导航、新建/收件箱入口，不直接发送消息、审批或执行 Git 操作。Escape 关闭并恢复触发时的焦点。

## 最近打开

复用当前快切与会话数据。只有用户明确选择一个会话，并且同一已就绪环境、项目、任务的消息历史成功加载，才把它计为最近打开。会话记录仅在当前窗口内保留，按环境和项目隔离，最多保留每项目六项。任务已移除或归档、当前环境未就绪，都不会显示旧记录。

快切清空查询与状态过滤时，当前项目的最近打开项优先出现在普通会话内，并标「最近打开」。操作入口、需要处理、运行中及验收中的排序不被普通项抢占；有查询或状态过滤时保持原逻辑。没有新快捷键、网络调用、持久化或自动进入另一环境。
