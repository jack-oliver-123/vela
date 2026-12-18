# GitHub PR / CI 只读查询

参考 [Conductor Checks](https://www.conductor.build/docs/reference/checks) 的交付前检查；在审查页展开 GitHub PR / CI，输入公开 PR 链接并明确点击查询。只查询 [PR 元数据](https://docs.github.com/en/rest/pulls/pulls#get-a-pull-request)、[当前 head 的 check runs](https://docs.github.com/en/rest/checks/runs#list-check-runs-for-a-git-reference) 与 [commit statuses](https://docs.github.com/en/rest/commits/statuses#get-the-combined-status-for-a-specific-reference)。最多各取一页 100 项并提示截断；空列表不解释为通过。即使最新一次查询为空或失败，也不复用之前的成功结果。

复用检索关键词：`GitHub CLI gh pr checks`、`Windows curl REST API`、`GitHub REST public pull requests check runs`。候选 [GitHub CLI](https://github.com/cli/cli) 需要安装和通常依赖登录上下文；现有锁定 reqwest 没有 HTTPS 后端。本变更复用 [Windows 随附的 curl](https://learn.microsoft.com/en-us/windows/curl/)，从系统目录启动一次性无窗口进程，不变更运行时依赖或 CSP。

后端严格解析链接、拒绝用户信息和查询参数，固定请求 api.github.com，禁用 curl 配置和环境转发、不加凭据、不跟随重定向、不接收任务路径、日志、提示词或证据。GitHub 公开接口有匿名限额；不支持私有仓库，也不推送、不创建 PR、不缓存远端内容。
