# 验收轮次与证据

Vela [原生历史实现](https://github.com/jack-oliver-123/vela/pull/14) 已区分验收轮次，Tauri 的审查区原先把所有步骤平铺。本变更恢复轮次和证据隔离。GitHub 复用检索关键词：`GitHub Actions workflow run artifacts`；参考 [GitHub 按运行下载产物](https://docs.github.com/en/actions/managing-workflow-runs/downloading-workflow-artifacts)，但远端 Actions 组件无法处理 Vela 本地验收。复用现有归一化事件和安全证据 IPC，不新增依赖、不访问远端。

按 `verify.result` 的首次 runId 出现顺序分组。默认跟随最新轮次，显式选择保留到任务切换。仅显示选中轮次的步骤和日志，无产物不查询；文件必须来自所选轮次与步骤的证据索引。切换轮次或打开另一个文件时，旧响应不得改变可见内容；实际读取错误就地显示。
