# 工作树端口：只查看当前分配

## 决策

在当前任务的「终端」页折叠显示现有核心任务快照中的受管工作树端口。只有已经分配槽位的工作树才显示分配值。数据环境断开或读取失败不沿用旧值。Windows 本地显示候选回环地址，WSL 只展示发行版内端口号，不假设系统会转发。显式点击才写剪贴板；不探测监听、打开浏览器、注入脚本、分配端口、启动服务或改变任务状态。系统剪贴板不支持应用内撤回；切换工作树只会重置界面复制反馈，不会清空剪贴板。

## 复用

GitHub 检索：`orca per-worktree browser localhost port`、`worktree private URL port forwarding`。Orca 的[工作树浏览器](https://github.com/stablyai/orca/blob/main/docs/site/content/docs/browser/overview.mdx)依赖其内嵌 Chromium、浏览器状态与转发机制；其[WSL 回环转发问题](https://github.com/stablyai/orca/issues/60585)也说明不能把分配号码当成 Windows 可达地址。Shipyard 的[工作区代理配置](https://github.com/cosscom/shipyard/blob/main/docs/guides/project-config.md)由独立代理发现监听和路由，与无网络动作的本地目标不符。两者只作范围对照，不引入其代码或依赖。直接复用 Vela 的核心 `Task.ports` 和现有剪贴板 API，无需新配置、持久化或 Tauri 命令。B9 浏览器/设计反馈与路线图 1020 均不在本改动范围。

## 验收

前端无头用例从生产页面打开任务终端，检查只读分配、复制失败、快切不会复用旧地址或反馈、释放后无分配、WSL 不显示 Windows 回环地址、断开后不留旧值，并确认没有网络探测或启动任务的 IPC。它不能证明实际监听、Windows 本机服务、WSL 转发或原生剪贴板。
