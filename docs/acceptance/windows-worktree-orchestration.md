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

本入口不覆盖 1004 的 10 轮组合复验、原生 Mission Control 前台呈现与操作、审批 UI、输入法和真实 Agent。也不代替 1007 轨道 B 的 Mission Control 实机开工门槛。没有隔离 Windows 时不得在路线图中勾选，Linux 编译通过也不算运行过真实 Job Object。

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

## 无模型 Windows CI

[主 CI](../../.github/workflows/ci.yml) 在面向 main 的 PR、main 推送和手动运行时要求以下两项通过。无需配置模型账号或密钥，工作流不会调用真实 ACP 验收脚本。

- `windows-worktrees` 调用[独立工作流](../../.github/workflows/windows-worktree-acceptance.yml)，继续要求三个真实进程、端口和回收记录。可单独手动重跑。日志位于 `windows-worktree-acceptance-log`。
- `native-windows` 运行完整 release 测试套件，并由[检查脚本](../../tools/check-windows-smoke.py)核对八个关键用例。删除、忽略、改名或过滤掉任一用例都会失败。ACP 使用本次构建的桌面程序 `--acp-fixture` 验证拒绝、单次允许、Diff 和临时 Git 提交。另含 ConPTY、任务隔离、取消审批、恢复与调度模型测试。

[桌面冒烟](../../apps/web/tests/windows-webview.cjs) 在同一台临时 Windows runner 上启动 release 程序，通过仅监听本机的调试端口用 Playwright 连接 WebView2。连接不可用时改用 Windows UI Automation 操作同一窗口，摘要记录实际路径。检查设置中显示的临时数据目录，运行环境体检，核对 ACP/MCP 空配置并关闭对话框。运行时不可用或页面未就绪会使检查失败。查看任务摘要及 `windows-smoke-<SHA>` 中的测试日志和交互失败截图。两类工件均保留三天。

这些记录不覆盖外部模型、生产图派发、终端画面渲染、托盘或全局快捷键。

## Windows 前台与批量验收

[2026-12-20 的 Windows CI](https://github.com/jack-oliver-123/vela/actions/runs/50562882575) 在 f233149 上通过三任务前台与五工作树后台检查。前台从待办收件箱打开工作树，核对各自路径与端口，三个模拟 Agent 同时等待审批。Gamma 停止，Alpha 允许一次，Beta 拒绝。界面逐项休眠，Core 重开核对请求、决定与资源释放，再归档删除。此记录覆盖调度前置条件。

在本地桌面进入「待办收件箱 → 批量验收」，选择同项目的 2–5 个待审查任务。后选任务可以等待先选任务通过。设置并发上限后点击「开始验收」。工作树不自动合并，未通过的任务可重试。打开对应会话处理审批或停止该项。调度器只运行受信项目的 fast 验收及其已配置的钩子，不调用模型。
