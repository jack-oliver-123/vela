# ADE 无头验收

`ade-browser.cjs` 加载 Vela 的生产前端，操作真实 React 控件，并用固定应答替代 Tauri IPC。它不打开桌面窗口，不连接真实 Agent，不读取用户仓库。

`CI / ade-headless` 在 Linux 上运行此套件；检查失败会使汇总检查失败，不使用账户或桌面会话。

也可在有 Node.js 24 和 pnpm 11 的 Linux/macOS 环境，从仓库根目录执行：

```sh
pnpm --dir apps/web install --frozen-lockfile
pnpm --dir apps/web build
TOOLS="$(mktemp -d)"
npm install --prefix "$TOOLS" --ignore-scripts --no-audit --no-fund playwright@1.59.1
"$TOOLS/node_modules/.bin/playwright" install chromium --only-shell
VELA_PLAYWRIGHT_MODULE="$TOOLS/node_modules/playwright" node apps/web/tests/ade-browser.cjs
```

有现成的兼容 Chromium 时，可跳过浏览器下载，将 `VELA_CHROMIUM_EXECUTABLE` 指向其可执行文件。外置浏览器只接收测试生成的本地产物；这个入口不能代替 Windows Tauri、真实 Agent 或系统集成验证。
