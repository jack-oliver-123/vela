# Vela v0.1.1004 实施与验收计划

[详细设计](../design/vela-v0.1.1004-detailed-design.md) · [PRD](../prd/vela-v0.1.1004-prd.md) · [路线与 DoD](../../../roadmap/v0.1.1004.md)

从 [1003 原生候选包](../../../release/v0.1.1003-native-preview.1.md) 开始。不覆盖用户数据库或历史发布包；各阶段单独记录代码接入与验收结果。下面是交付顺序，不是完成声明。

| 阶段 | 改动范围 | 放行证据 |
| --- | --- | --- |
| M1 桌面与审批 · D1 | `apps/native` 接入托盘、通知、角标、三个热键和前台审批；`vela-core` 收紧请求与决策事务 | 请求去重、前后台切换、冲突和取消测试；隐藏期间流式输出与审批，恢复原窗口逐条对账；四档 DPI 与重启实测。 |
| M2 任务投影与调度 · D2 | 任务独立游标、审批队列、受管资源租约、休眠/唤醒、停止与归档 | 3、5 路真实 Git 树，验证端口、Job、游标、检查点互不串扰；各生命周期 10 轮，拒绝脏树删除、配置变更和错分支唤醒。 |
| M3 运行中交互 · D2 | Steer 能力协商、FIFO Queue、取消审计、专注态交互终端 | 两任务交错输入，检查顺序与取消记录；终端中文往返、子孙进程和端口回收；只读输出不能写入。 |
| M4 双引擎与工具 · D3 | 自研内核、两个真实 ACP 适配器、统一 MCP、doctor | 未知或不受控适配器不得创建任务；分别在三种真实引擎验证流式、拒绝/允许、Diff、本地提交和恢复。Serena、Playwright 各验证一次拒绝及授权，检查全局策略未变。 |
| M5 发布门禁 · D4 | 原生便携包、图形性能与长稳测试 | 解压检查运行依赖；记录刷新率、帧间隔 p95、空载私有内存与长任务内存曲线。逐项关联 DoD，未验证不发布。 |

## 2026-12-12 至 12-13 · 本地验证记录

本节对应 1004 工作区，不代表已发布的 1003 包具备这些功能。

| 检查 | 结果与范围 |
| --- | --- |
| 开发基线 | 1003 已发布为 [v0.1.1003-native-preview.1](https://github.com/jack-oliver-123/vela/releases/tag/v0.1.1003-native-preview.1)。1004 工作区版本号已独立，未发布。`pnpm -r typecheck`、`pnpm -r lint`、协议包 4 项测试、Web 12 项测试、worktree-win 19 项测试和 `pnpm -r build` 通过；worktree-win 的 Junction fallback 用例曾在系统临时目录清理阶段遇到一次 `EPERM`，单独复跑通过，测试代码未改。 |
| 原生构建 | 2026-12-13 最终验证：`fmt --check`、`check --locked --all-targets --workspace`、Release Clippy `-D warnings`、Release 构建均通过。默认测试 35 项通过（GPUI 4、Core 30、native 1），3 项真实集成按设计忽略；桌面专项 2 项、Claude/Serena/Playwright 三项真实集成分别通过。Windows 系统临时目录出现权限竞争时，仅在本次命令会话将 `TEMP`/`TMP`/`TMPDIR` 指向仓库 `target/test-tmp` 后复跑，业务断言未放宽。 |
| 开发包 | `dev.1`、`dev.2` 均早于最终代码，已作废。2026-12-13 最终重建 `release/vela-0.1.1004-dev.3-win-x64.zip`，大小约 11.8 MB，ZIP SHA-256 `6123e66622d3de7c11b6fb0b5e6e49765fea9c8a1914b06851d1767105283ed6`；解压目录内 `README.txt`、`Vela.exe`、`vela-native.exe` 均逐项匹配 `SHA256SUMS.txt`。解压版 doctor 在空目录返回未配置且不创建文件。未在干净系统验证运行时依赖。 |
| 空载私有内存 | 2026-12-13 复测：Release 可见主窗口，隔离空数据目录，`GetProcessMemoryInfo` 的 `PROCESS_MEMORY_COUNTERS_EX.PrivateUsage` 每 5 秒采样。5–25 秒均为 86,806,528 字节，30 秒为 86,765,568 字节。采样峰值约 86.81 MB，低于 100 MB。只代表本机空载短测。 |
| 桌面冒烟 | `apps/native/tests/desktop_smoke.rs` 使用隔离 `VELA_HOME` 启动真实 `vela.exe`，连续 3 轮发送 `WM_CLOSE` 后确认窗口隐藏、进程存活、无新窗口；依次投递三个 `WM_HOTKEY` ID，确认同一进程、同一 HWND 恢复可见。未模拟物理按键，未覆盖实际热键冲突、后台审批与流式对账、Toast 弹出、任务栏角标视觉与 DPI。 |
| 并发 | 单独运行 `five_managed_tasks_isolate_approvals_ports_checkpoints_and_stop_audits` 10 轮，共 50 个真实 Git 工作树，110.2 秒。每轮 5 个模拟 Agent 子进程同时待审批，检查槽位、双端口、检查点、停止拒绝与排队取消、端口占用拒绝休眠、唤醒及归档。全部通过，无 `EBUSY`，每轮末未发现本次新增的 `vela.exe` / `vela-native.exe` 进程。未逐级跟踪所有子孙 PID。 |
| 运行中交互 | Mock 流式插话在当前轮收到回执，不带入下一轮。其他引擎未协商 Steer 时明确拒绝。FIFO 排队接入内核和 ACP，旧轮消息与退出回调隔离，重开数据库不重放挂起命令。界面投影按任务游标去重。 |
| 验收命令 | 受信环境变量、子目录、越界拒绝、双管道各 4,000 行输出、停止验收后立即归档通过。同名步骤按运行 ID 和步骤序号区分。 |
| 交互终端 | ConPTY 终端核心测试通过：两个任务同时打开终端、中文命令输入、任务输出互不串扰、`mode con` 回读 30×100 尺寸、打开时拒绝休眠/归档、关闭后 shell 与 PowerShell 派生的子进程均退出、重复关闭与已关闭写入被拒、打开/关闭审计事件存在。GPUI Terminal 标签已接入，但未做窗口级实机操作。 |
| ACP 准入 | `initialize`、`session/new`、`session/prompt`、`session/load` 夹具覆盖，同号双向 RPC 不混用。拒写探针要求会话、操作类型和路径吻合，拒绝前后探针文件均不存在。程序、参数、环境及预置引擎相关 SDK 或 CLI 纳入摘要。未通过探针或摘要漂移时禁止创建任务。 |
| Claude 实测 | `@agentclientprotocol/claude-agent-acp@0.117.0` 在 Job 内通过拒写探针。`live_claude_managed_write_restore_and_commit` 2026-12-13 复跑通过：流式输出、`allow_once` 写入、受管 Worktree Diff 和本地提交均通过，原分支未变。原生 `session/load` 在 Claude 代理包 0.117.0 中仍返回 `Resource not found`；当前使用新 ACP 会话并把 Vela 中可见历史重新拼入当前请求的回退恢复路径。不能宣称原生 `session/load` 已通过。 |
| Codex 实测 | `@agentclientprotocol/codex-acp@2.14.1` 使用 `VELA_HOME/codex-home` 后，先前的目录权限错误变为认证失败 `Authentication required`。`--probe-engine` 退出 1，禁止选择。宿主 CLI 登录不等于该独立目录已登录。未复制凭据。 |
| MCP 工具链 | 仅向已信任且显式列入 `mcpServers` 的仓库开放，外部 ACP 不直接获得原始命令。`serena-agent==2.1.0` 通过 Job 启动，协商 `2025-11-25`，只读检索工具经内核 `/mcp` 发起。拒绝后无结果、无文件写入；允许一次后返回 `README.md` 中的 `base`，`mcp.tool_result` 恰好一条，任务树保持干净。Playwright 2026-12-13 使用 `VELA_PLAYWRIGHT_CLI` 指向已安装 CLI、`PLAYWRIGHT_MCP_BROWSER=webkit`、`PLAYWRIGHT_BROWSERS_PATH=target/mcp-browser-cache` 通过同一拒绝/允许路径；默认模板尚未自动发现该 CLI/浏览器。两者均未修改全局策略。 |
| 审批授权 | 全局匹配按 Deny、Ask、Allow 排序，未命中不拦截。Ask 显示规则与原因，决策时复查新增 Deny。`allow_session` 与决策同事务写入，授权按会话和完整目标精确匹配，`%`、`_` 不会扩大权限。外部适配器仅收到 `allow_once`，不修改全局策略。 |
| doctor | 只读当前 `native.db`，不创建新库、不获取应用独占锁、不触发中断恢复。检查已安装的适配器包名与版本，并要求探针记录版本和 `auth/status` 登录态一致；缺失、漂移或未登录均判失败。隔离环境实测 Windows 11、Credential Manager、Job Object、uvx/npx、Claude 登录通过。Codex 独立目录未登录、MCP 尚未在该目录配置，整体退出 1。`adapter_version_drift_is_rejected_and_diagnosed` 定向测试通过。解包后的 doctor 在空目录返回未配置且未创建任何文件。 |
| 自研内核 | JSONL 进程夹具验证中文双分片、工具结果二次回传、FIFO、无效 JSON 中断及停止回收。3 次响应合计 9 个新输入、27 个缓存输入、6 个输出 token。`/compact` 之后不重放旧上下文。目录遍历跳过 Junction、Git 元数据与受保护文件。未接入真实推理提供方和成本计算。 |
| 本地提交 | 受管任务使用临时索引预览，文件变化后拒绝陈旧快照。隔离 Git 测试确认中文文件提交后任务树干净、主分支 HEAD 不变，写入 `git.committed`。尚未进行窗口级点击验收。 |

**发布门禁未通过**。实机报告 RTX 3050 Laptop GPU、2560×1440、59 Hz。未验证四档 DPI、重启、60/120 Hz 五路流式叠加万行 Diff 的帧间隔 p95、长任务内存曲线。终端尚未实测方向键、全屏 TUI、IME 候选窗和长时间输出。外部 ACP 的第二个真实适配器仍被 Codex 独立目录未登录阻塞；Claude 原生 `session/load` 仍失败，只通过回退恢复。其余真实引擎与 MCP 结果见表格。

## 自动化基线

在 Windows x64 从仓库根运行。核心集成测试调用同一构建模式的应用及 Job helper，先构建再测试。用户临时目录不可写时，可仅在当前 PowerShell 会话把 `TEMP` 和 `TMP` 指向可写的短路径。

```powershell
$env:Path = "$HOME\.cargo\bin;$env:Path"
$tmp = Join-Path (Get-Location) 'target\test-tmp'
$env:TEMP = $tmp
$env:TMP = $tmp
$env:TMPDIR = $tmp
pnpm check:docs
cargo +nightly fmt --all -- --check
cargo +nightly clippy --locked --release -p vela -p vela-core -p vela-native --all-targets -- -D warnings
cargo +nightly build --locked --release -p vela -p vela-native
cargo +nightly test --release --locked -p vela -p vela-core -p vela-native -- --test-threads=1
cargo +nightly test --release --locked -p vela --test desktop_smoke -- --ignored --test-threads=1 --nocapture
.\target\release\vela-native.exe doctor
```

真实外部集成单独执行。Claude 需要已授权的本机登录并会产生模型调用。Serena 需要 uvx 与 `serena-agent==2.1.0`。Playwright 当前实测还需显式设置 `VELA_PLAYWRIGHT_CLI` 为本地 `@playwright/mcp/cli.js`、`PLAYWRIGHT_MCP_BROWSER=webkit` 和 `PLAYWRIGHT_BROWSERS_PATH` 为含 WebKit 的缓存目录；默认模板自动发现尚未交付。都在临时仓库内运行，不对当前项目提交。

```powershell
cargo +nightly test --release --locked -p vela-core live_claude -- --ignored --nocapture
cargo +nightly test --release --locked -p vela-core live_serena -- --ignored --nocapture
$cli = Get-ChildItem -LiteralPath "$env:LOCALAPPDATA\npm-cache\_npx" -Recurse -Filter 'cli.js' -ErrorAction SilentlyContinue |
  Where-Object { $_.FullName -match 'node_modules[\\/]@playwright[\\/]mcp[\\/]cli\.js$' } |
  Select-Object -First 1 -ExpandProperty FullName
$env:VELA_PLAYWRIGHT_CLI = $cli
$env:PLAYWRIGHT_MCP_BROWSER = 'webkit'
$env:PLAYWRIGHT_BROWSERS_PATH = Join-Path (Get-Location) 'target\mcp-browser-cache'
cargo +nightly test --release --locked -p vela-core live_playwright -- --ignored --nocapture
```

## 专项验收记录要求

- **M1**：记录首次同步的最高序号，关闭窗口后核对原 PID 仍在。用两个任务分别持续输出和请求审批；反复开关窗口，比较数据库与界面中每个 `seq`、`reqId` 的出现次数。检查后台只通知一次、前台不通知、角标归零。输入框、其他应用、长按和陈旧请求均不得批准。显式退出再启动、系统重启分别验证中断审计与不重放。100%、125%、150%、200% 各核对 01–05、热区及窗口控制。
- **M2/M3**：记录每轮任务 ID、目录、分支、端口、根/子 PID、结束状态与耗时；停止后端口可绑定，休眠后槽位可复用，归档后目录消失。任何 `EBUSY`、孤儿、漏审计或串任务均不通过。
- **M4**：保留脱敏的适配器版本、摘要与协商结果。对照拒绝前后文件哈希，恢复前后核对上下文、工具与附加目录。缺账号、适配器或服务时标为未验证，不改用 Mock 充数。
- **M5**：同一 release 包分别在 60/120Hz 下测 5 路流式 + 10,000 行 Diff，同时滚动、切换任务。记录设备、分辨率、采样时长、实际帧率及 p95；空载私有内存须低于 100MB，长稳连续采样，不能用工作集代替私有内存。
