# Vela

面向全栈个人开发者的 Local-first 智能体开发环境（ADE），Windows 端优先（Web + Tauri 2 桌面端）。

## 核心文档
- 版本路线与拆版范围：`ROADMAP.md`
- 工程宪法（供 AI Coding Agent 与协作者）：`AGENTS.md`
- 纸感极简视觉规范：`DESIGN.md`
- 活跃避坑错题本：`LESSONS.md`
- 完整需求、架构与详细设计：`docs/`

## 0.1.1002 本机 Web

Windows x64，需 Git 和 Node `22.13+`（22.x）、24.x 或 26+；使用 `pnpm@9.15.0`。

```powershell
pnpm install --frozen-lockfile
pnpm build:portable --label 0.1.1002-preview.1
.\release\vela-0.1.1002-preview.1-win-x64\vela.cmd
```

打开 `http://127.0.0.1:47810/`。包内 `app/web` 来自可独立复用的 `apps/web/dist`；源码验收也可先运行 `pnpm --filter @vela/web build`，将 `VELA_WEB_DIR` 指向该绝对路径，再运行 `pnpm --filter @vela/cli start start`。用同一入口的 `status`、`stop` 查看或停止守护进程。

在 Web 注册本机 Git 仓库，核对并信任配置后再建任务。仓库级示例见 [.vela.yaml](.vela.yaml)，本机覆盖写入 `.vela.local.yaml`；`DB_SCHEMA` 等隔离变量由每个任务的配置展开，Vela 不自动建删数据库。默认 Agent 为内置 Mock；使用 `ACP 自检` 查看外部适配器能否协商及确认写入审批覆盖。

### 使用实际 Claude ACP

受限适配器只接受固定版本和已知摘要，校验失败时 Web 仍会启动但禁止建任务。先在仓库外安装固定依赖（使用锁文件里的离线缓存或正常 npm 源）：

```powershell
npm install --prefix C:\Tools\vela-claude '@agentclientprotocol/claude-agent-acp@0.117.0'
$env:VELA_CLAUDE_ACP_DIR = 'C:\Tools\vela-claude'
.\release\vela-0.1.1002-preview.1-win-x64\vela.cmd
```

该模式只开放 `Read / Write / Edit`，强制 `default` 审批模式，关闭自动/旁路模式，设置源为空并禁用外部 MCP；`Write`/`Edit` 在执行前请求 Vela 审批。不要同时设置 `VELA_AGENT_COMMAND`。这是审批边界，不是 OS 沙箱；Job Object 与进程树回收仍由 1003 交付。适配器及其 Claude CLI 可使用自己的配置目录，Vela 不读取登录凭据。

见 [1002 需求](docs/prd/vela-v0.1.1002-prd.md)、[详细设计](docs/design/vela-v0.1.1002-detailed-design.md) 和 [验收计划](docs/plan/vela-v0.1.1002-implementation-plan.md)。这是本机 Web 构建入口，不等同于正式发布；受管 Worktree 的 Windows Job Object 门槛仍见 [1003](docs/roadmap/v0.1.1003.md)。
