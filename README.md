# Vela

面向全栈个人开发者的 Local-first 智能体开发环境（ADE），Windows 端优先（原生 Rust 桌面）。

## 核心文档
- 版本路线与拆版范围：`ROADMAP.md`
- 工程宪法（供 AI Coding Agent 与协作者）：`AGENTS.md`
- 纸感极简视觉规范：`DESIGN.md`
- 活跃避坑错题本：`LESSONS.md`
- 完整需求、架构与详细设计：`docs/`

## 0.1.1003 全栈 Rust 原生桌面

Windows 11 x64。发布包运行**不需要 Node.js、浏览器、Tauri 或 WebView2**。源码构建需要 Rust nightly MSVC（GPUI 宏需要 nightly）、Visual Studio C++ Build Tools 与 Windows SDK；`gpui-fast` 使用 Direct3D。

```powershell
pnpm install --frozen-lockfile
pnpm build:native
.\target\release\vela.exe
```

生成便携包：

```powershell
pnpm build:portable --label 0.1.1003-native-preview.1
.\release\vela-0.1.1003-native-preview.1-win-x64\Vela.exe
```

原生版由 `apps/native`（GPUI Kit）和 `crates/vela-core`（SQLite、Git Worktree、Job Object、审批与事件）组成。界面按 [五张 UI 定稿](docs/design/mockups/README.md) 实现首页、对话、Agents 总览、专注 Diff 和 Verify。数据写入 `%USERPROFILE%\.vela\native.db` 与 `.vela\wt`，可用 `VELA_HOME` 隔离。

当前内置 Agent 明确标记为模拟器；尚未通过审批覆盖自检的外部适配器会被拒绝启动。托盘、Toast、全局热键和外部 ACP 适配器仍待接入。旧 Tauri/Web 预览保留在 `build:portable:legacy`，不要与原生版同时写入同一数据目录。

原生版路线与验收：[1003 路线](docs/roadmap/v0.1.1003.md) · [原生候选包记录](docs/release/v0.1.1003-native-preview.1.md) · [PRD](docs/archive/legacy/prd/vela-v0.1.1003-prd.md) · [设计](docs/archive/legacy/design/vela-v0.1.1003-detailed-design.md) · [计划](docs/archive/legacy/plan/vela-v0.1.1003-implementation-plan.md)。

在 Web 注册本机 Git 仓库，核对并信任配置后再建任务。仓库级示例见 [.vela.yaml](.vela.yaml)，本机覆盖写入 `.vela.local.yaml`；`DB_SCHEMA` 等隔离变量由每个任务的配置展开，Vela 不自动建删数据库。默认 Agent 为内置 Mock；使用 `ACP 自检` 查看外部适配器能否协商及确认写入审批覆盖。

### 使用实际 Claude ACP

受限适配器只接受固定版本和已知摘要，校验失败时 Web 仍会启动但禁止建任务。先在仓库外安装固定依赖（使用锁文件里的离线缓存或正常 npm 源）：

```powershell
npm install --prefix C:\Tools\vela-claude '@agentclientprotocol/claude-agent-acp@0.117.0'
$env:VELA_CLAUDE_ACP_DIR = 'C:\Tools\vela-claude'
.\release\vela-0.1.1003-preview.1-win-x64\vela.cmd
```

以上旧版说明仅适用于保留的 preview.1 兼容入口。原生版当前不启动未验证的外部适配器。

见 [1002 Web 需求](docs/archive/legacy/prd/vela-v0.1.1002-prd.md)、[1003 原生桌面路线与验收门槛](docs/roadmap/v0.1.1003.md)。本机候选包不等同于正式发布。
