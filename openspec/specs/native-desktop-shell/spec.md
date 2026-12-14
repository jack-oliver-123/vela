# native-desktop-shell Specification

## Purpose
TBD - created by archiving change v0-1-1003-native-desktop. Update Purpose after archive.
## Requirements
### Requirement: 原生五态界面

桌面端 SHALL 以 GPUI 提供首页、对话、Agents 总览、专注 Diff 与 Verify 五个界面，并支持中文输入与中文回复。

#### Scenario: 五个界面均可打开

- **WHEN** 启动 `Vela.exe`
- **THEN** 五个界面都能打开，中文输入与新回复正常显示

### Requirement: 不依赖 Web 运行时

发布包 SHALL 不包含 Node.js、浏览器、Tauri 或 WebView2；二进制依赖中不得出现 WebView2 或 Chromium。

#### Scenario: 检查运行依赖

- **WHEN** 对发布包执行依赖检查
- **THEN** 未发现 Node、WebView2 或 Chromium 依赖，`Vela.exe` 可直接启动

