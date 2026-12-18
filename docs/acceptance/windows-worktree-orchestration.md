# Windows 五工作树无头验收

在**隔离 Windows VM 或 runner**中，从当前提交根目录运行。需 Windows Git、MSVC、Rust nightly 和已经缓存的 Cargo 依赖。测试不会联网下载、启动桌面、使用用户任务或外部 Agent。准备依赖可另行执行 `cargo +nightly fetch --locked`。

```powershell
powershell.exe -NoProfile -File .\tools\test-windows-orchestration.ps1 -ConfirmIsolatedRunner
```

可指定 `-TargetDir C:\vela-ci-cache` 复用编译产物；不要传入用户的 Vela 数据目录。脚本为本次执行分配临时 profile 和 Git 配置；验收用例再创建独立 Core 临时根与本地仓库，只连接本机回环端口。脚本强制使用本次构建的 Windows helper，执行失败、没有运行用例或缺少三个输出记录均失败。

## 三条实测记录

| 记录 | 证据 |
|---|---|
| 五项同时运行 | Core 启动五个受管 Worktree 的真实 verify job。每个子进程在各自端口返回自己的任务 ID 与工作目录，独立槽位、目录、端口且五项均在验收中。 |
| 停一项，其余四项不受影响 | 被停任务产生取消事件，其监听端口可重新绑定，其余四项仍各自响应。 |
| 回收与复用 | 已停止任务可休眠、唤醒和归档；补入任务复用释放的槽位。结束后无残余任务、受管目录、Git Worktree 注册和测试监听端口。 |

历史参考：[PR #25 Windows job](https://github.com/jack-oliver-123/vela/actions/runs/50014872087/job/154173376445) 的既有五任务 mock 审批隔离测试和真实终端测试均曾通过。它们不是本入口的运行结果。只有当前提交在 Windows 产生上述三条记录，才能登记这一独立无头用例通过。保留提交 SHA、runner OS、三条记录和测试退出状态。

本入口不覆盖 [1004](../roadmap/v0.1.1004.md) 的 10 轮组合复验、原生 Mission Control 前台呈现与操作、审批 UI、输入法和真实 Agent。也不代替 [1007 轨道 B](../roadmap/v0.1.1007.md#轨道-b--多-worktree-dag-编排) 的 Mission Control 实机开工门槛。没有隔离 Windows 时不得在路线图中勾选，Linux 编译通过也不算运行过真实 Job Object。

## 隔离 GitHub runner

[独立工作流](../../.github/workflows/windows-worktree-acceptance.yml) 可在可见后手动触发，也在相关验证文件变动的普通 PR 中运行。
它在短生命周期 Windows runner 上先下载锁定依赖，再离线运行工作树验收，不使用用户桌面、外部模型或发布凭据。
成功仍只证明后端隔离和回收，不代表 Mission Control 前台验收或自动编排已通过。

### Git for Windows 模板初始化回归

PR #26 的隔离 Windows 首跑（50239328040 / 154947856417）在建仓时
报 `fatal: The empty string is not a valid path`：`--template=` 传了空路径，
五个工作树还未启动。本地修复向 Git 传独立的临时空模板绝对路径，
路径以单个参数传递；原隔离 runner 的 Git 配置和禁用 hooks 设置均保留。
Linux 上用真实 Git 跑相同 Rust 初始化函数，已验证 main 分支和未生成
模板 hooks；Windows 与五工作树并行仍待重跑。
