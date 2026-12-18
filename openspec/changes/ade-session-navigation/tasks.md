## 1. 会话导航

- [x] 在侧栏加入标题、仓库和分支搜索，复用已有状态分组。
- [x] 可按仓库筛选，支持空结果恢复及键盘打开。
- [x] 覆盖搜索归一化、组合筛选、分组顺序及历史条目。
- [x] 用无头浏览器从桌面 React 入口验证点击、键盘导航、快切时的事件/Diff 隔离，以及按 Enter 拒绝不误触允许。
- [ ] Windows WebView2 前台实机验收（不阻塞无头验收）。

### 无头复现

先运行 `pnpm --dir apps/web typecheck`、`pnpm --dir apps/web test` 和 `pnpm --dir apps/web build`。生产构建后，用已安装的 Playwright 1.59.1 运行 `node apps/web/tests/ade-browser.cjs`；若 Playwright 安装在仓库外，设置 `VELA_PLAYWRIGHT_MODULE` 指向其模块路径。可选用 `VELA_CHROMIUM_EXECUTABLE` 指定无头 Chromium 可执行文件。脚本通过模拟 Tauri IPC 在 Chromium 中执行，不访问真实仓库或模型账户。
