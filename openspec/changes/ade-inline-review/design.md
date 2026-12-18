## Reuse check

检索词：`BloopAI vibe-kanban reviewing code inline diff comments`、`Emdash review agent diff inline comments`、`git unified patch format old new hunk counters`。[Vibe Kanban 的逐行审查](https://github.com/BloopAI/vibe-kanban/blob/74bc374365d20ec19f849c1cd98d66e8a69c89d9/docs/reviewing-code.mdx)用于确认交互模式；仓库 Apache-2.0、最近推送 2026-12-05；其客户端与服务并不是 Vela 的 Windows WebView2 插件，未复制其代码或使用其发评论功能。优先复用 Vela 现有 Diff 文件选择、Git IPC 和 Radix 控件，无新增运行时或依赖。

## Anchors and data

基于已有真实 `vela_diff` 文本和 [Git patch 格式](https://git-scm.com/docs/diff-format)，只解释有效 hunk 的旧/新范围。删除从旧侧定位，新增和上下文选新侧；重命名前后的路径各自从对应头取得。无法安全解释的路径、二进制变化及无有效 hunk 的内容不可锚定。

草稿归当前窗口内的任务与工作树；切任务、切面板或打开提交预览不会共享或清除原任务的草稿。查看预览不提供评论入口。同一份原样 Diff 重读不变；第一次成功读取变更后的 Diff 后，旧锚永久标记过期，即使后来 Diff 回到原样。Diff 正在重新读取或读取失败时，不导出未确认的锚。草稿不写磁盘，窗口关闭即清除。显式复制只格式化安全相对路径、侧别、行号和操作者自己写的评论；没有发送、审批或执行命令。

## 加入当前会话输入

在现有行审查对话框预览有有效锚点的草稿。当前环境、会话和工作树隔离审查草稿；不通过选择器跨任务。Diff 必须读出；预览后源评论、Diff 或目标消息修订变化，旧预览不可应用。当前输入非空时必须显式勾选追加，原内容（包括空白）保持不变。复用会话草稿的比较后写入，不调用 prompt、排队、提交、审批或 PR 评论。用户可以在发生任何后续输入编辑前撤销添加；添加后成为普通的本地消息草稿，发送仍由用户独立决定。
