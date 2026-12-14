# @vela/desktop（旧 Tauri 2 兼容入口）

**当前原生主线已迁至 [`apps/native`](../native) + [`crates/vela-core`](../../crates/vela-core)，发布包不再加载 WebView2。** 本目录仅保留 preview.1 的 Tauri 对照实现，不再作为 1003 交付入口。

[1003 详细设计](../../docs/archive/legacy/design/vela-v0.1.1003-detailed-design.md) · [本机验收](../../docs/archive/legacy/plan/vela-v0.1.1003-implementation-plan.md)

在仓库根目录执行 `pnpm build:portable --no-zip`，从 `release/vela-0.1.1003-preview.1-win-x64` 启动 `Vela.exe`。不要单独复制 EXE 或直接运行 `target/release/vela-desktop.exe`：它需要同目录的 `node.exe`、`vela-native.exe` 和 `app/`。`vela.cmd doctor` 检查原生环境。`VELA_HOME` 可隔离数据，`VELA_PORT` 指定无现存服务时的端口。

- 只复用版本、PID 与端口一致，且实际提供 Web 产物的本机服务。旧版本不兼容时先保存任务，并用旧版 CLI 停止服务；不自动抢占。
- 顶栏关闭或 Alt+F4 隐藏到托盘。左键托盘图标恢复，右键退出桌面后 `velad` 仍运行。需要停服务时先退出桌面再 `vela.cmd stop`，否则监护线程会重新拉起。
- 运行期间系统热键 Ctrl+K、Ctrl+B、Ctrl+反斜杠会唤起窗口。Enter/Esc 只在应用内按焦点处理。Ctrl+K → 开启桌面通知可启用后台审批 Toast。任务栏圆点表示有待处理任务，不显示正文。
- 只向当前 loopback 页面授予窗口控制和注意力提示，不开放文件、命令执行或凭据 IPC。Job helper 和凭据库位于 `packages/worktree-win/native`，Windows 开发及运行测试前先 `pnpm build:native`。
