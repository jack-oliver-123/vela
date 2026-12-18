## 复用评估

检索关键词：`git worktree add -b start branch`、`Vibe Kanban workspace base branch`。

- [Vibe Kanban 的基准分支 UX](https://github.com/BloopAI/vibe-kanban/blob/09576b3e6589abe3ee11d090fc1abd506bc39272/docs/getting-started.mdx)（Apache-2.0，固定到已核对的 HEAD）提供对照；完整集成会引入第二套任务、工作树和 Node 构建链，不复用代码。
- 继续使用已由 Vela 安装前置和 Windows 配套路径要求的系统 Git（[上游 worktree 文档](https://github.com/git/git/blob/2b8f67cf026274450a444a363100d33b45040298/Documentation/git-worktree.adoc)，GPL-2.0）。本变更不复制实现、不增加依赖。

## 实现边界

侧栏与创建流程不变；仅在可信项目的隔离工作树模式列出本地分支。默认仍是当前检出。显示时去掉 `refs/heads/`，传递仍用全名。切换项目或模式时清除选择；列表不可读时只允许默认结果并显示错误。

核心持工作区锁重新枚举真实非符号本地 refs，精确匹配所选值并使用对应的固定提交作为 start-point 与任务 `base_ref`。缺失、远端引用、标签和表达式均不回退到默认。原 checkout、分支和内容不改变，不 fetch。WSL bridge 增添独立方法，旧核心仍能使用默认创建路径。

基准分支仅改变新工作树的起点和 Diff 基线；审查页面的集成/交付仍要求用户核对现有审批卡片上的目标（主仓库当前检出），此次未重定义目标分支。
