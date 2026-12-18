# PR 交付摘要

[Conductor Checks](https://www.conductor.build/docs/reference/checks) 将 Git、验收与 PR 状态放到交付前统一检查。本切片提供可复制的本地交付摘要，不假装具备远端集成。GitHub 复用检索关键词：`GitHub cli gh pr checks`、`GitHub cli PR body template`。候选 [GitHub CLI](https://github.com/cli/cli) 能读取远端 checks，但需要远端关联和登录；模板不掌握本地工作树或验收记录。Vela 的现有交付动作可能推送或创建 PR，因此不调用它、不引入新依赖。

- 在审查页主动生成，重新调用只读 Git Diff，仅导出文件数；不复制 diff、文件路径或日志。
- 仅导出格式受控的任务 ID 和 Vela 托管分支；任务标题、证据路径和命令输出不导出。
- 仅汇总最近本地验收的已记录步骤；明确不保证对应当前改动、未查询远端 PR/CI。
- 剪贴板不可用时可手动选中文字。
