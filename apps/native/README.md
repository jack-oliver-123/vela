# @vela/native

由 1003 原生预览版演进的 GPUI Kit 桌面。运行不依赖 Node.js、WebView2、Tauri 或浏览器。

```powershell
cargo +nightly build --release --locked -p vela -p vela-native
.\target\release\vela.exe
```

- 界面：`src/ui.rs`，对应 [五张 UI 定稿](../../docs/design/mockups/README.md)。
- 核心：`../../crates/vela-core`，包含 SQLite、Git Worktree、审批、Diff、Verify 与 Job Object 启动。
- 模拟 Agent：同一 `Vela.exe --mock-agent` 子进程，明确标记模拟模式。
- 数据：`%USERPROFILE%\.vela\native.db` 与 `.vela\wt`；`VELA_HOME` 可隔离。

## 1005 预览验收

- 可选把 Linux x64 核心 `vela-wsl` 安装到 WSL2 的 `~/.local/bin`，在命令面板选择发行版；仓库必须位于 `/home` 等 Linux 原生文件系统。令牌只经受限管道和一次性 loopback 握手传递。
- Verify 保留退出码、原始日志与 `${VELA_ARTIFACTS_DIR}` 证据，可在面板预览；失败摘要回喂和临时集成检查都需明确批准。命令面板含只读预审与 Push/草稿 PR/MR。
- `Ctrl+Shift+T` 打开 Today/账本，`Ctrl+Shift+D` 切换深浅色。记忆索引写入核心数据目录，默认关闭并按会话开关注入。

- 托盘安装成功时关闭窗口只隐藏，右键托盘可退出或切换通知。`Ctrl+K` 打开命令面板，`Ctrl+B` 切换侧栏，`Ctrl+\` 切换审查区。审批快捷键仅对前台已聚焦的审批控件生效。系统集成仍待实机验收。
- 任务运行时可插话或排队，插话需收到引擎确认。停止会拒绝未决审批和钩子；未决自动复验不会在重启后恢复。
- Verify 使用受信配置的任务环境和工作目录，Shell 显示只读输出。
- 专注态的 Terminal 标签通过 `vela-native.exe terminal` 启动 ConPTY，按任务隔离；输入按行发送，支持 Ctrl+C 和清屏，停止任务会关闭终端。方向键和全屏 TUI 尚未做原始按键映射。
- 新任务弹窗可注册外部 ACP 命令并运行准入探针；只有探针确认握手、会话和写入审批覆盖后才允许创建任务。外部会话 ID 会持久化，后续轮次优先 `session/load` 恢复。固定版本 Claude ACP 使用受限 `_meta.claudeCode` 配置，探针确认写入前请求 `reject_once` 且拒绝后文件不变；该配置禁止外部 MCP。
- MCP 服务器支持 stdio 探针和 Serena/Playwright 模板；只有 `initialize`/`tools/list` 通过的服务器才会随 ACP 会话下发。`tools/call` 走同一审批与会话授权链。真实 Serena/Playwright 仍未验收。
- `vela-native.exe doctor` 除 Windows、凭据与 Job 外，还报告 ACP/MCP profile 状态及 MCP 运行时 PATH；profile 检查使用隔离数据目录，不占用运行中的数据库。
- 新任务默认使用 `vela-builtin`：固定稳定前缀加上仓库 AGENTS.md，内置 `read_file`/`glob`/`grep`/`write_file`，动态信息只附在最新用户消息；写入前必须审批。支持 `/status`、`/compact` 与估算 token 记账；真实模型路由和成本计算尚未启用。

构建 GPUI 宏需要 Rust nightly；发布产物运行不需要 nightly。测试步骤与未验证项见 [1004 实施与验收计划](../../docs/archive/legacy/plan/vela-v0.1.1004-implementation-plan.md)。
