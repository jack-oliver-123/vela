# Vela v0.1.1001 Windows ACP PoC（M0-3）

**预览版复验结论**：发布包已通过 Claude Code 的真实 ACP v1 接入和显式审批验收，默认写入审批覆盖仍有缺口。复验使用 Windows x64 上从 GitHub 下载并核对 SHA-256 的 `v0.1.1001-preview.1`，运行 `@agentclientprotocol/claude-agent-acp@0.117.0`，使用本机已有的 Claude 登录和一次性 Git 仓库。见 [GitHub 预览版](https://github.com/jack-oliver-123/vela/releases/tag/v0.1.1001-preview.1)。

| 复验项 | 观察结果 |
| --- | --- |
| 真实 ACP 会话 | `initialize`、`session/new`、`session/prompt` 走通。浏览器点击发送并显示 Claude 的中文流式回复。 |
| 显式审批 | 在测试仓库的 `.claude/settings.json` 设置 `permissions.defaultMode` 为 `default`、`permissions.ask` 为 `["Write"]`。Vela 收到真实审批回调和 `L1_LOCAL_REVERSIBLE` 的规则名、原因。API 拒绝后目标文件未创建，允许一次后文件创建成功，Git Diff 显示实际改动，提交只落在 Worktree 分支。审批挂起时取消成功。 |
| 默认审批覆盖 | 同一发布包在未设置项目级 `Write` 审批规则时，Claude 成功写入测试文件，Vela 收到 0 条审批请求。该配置的写入审批覆盖仍待收口，见 [v0.1.1002](roadmap/v0.1.1002.md)。 |
| 信任、鉴权与清理 | 拒绝未信任仓库创建任务、缺失 Token、非法 Origin 和重放引导码。删除有未提交改动的 Worktree 返回 409，提交后清理成功，分支保留，daemon 正常退出。 |

这轮只复验了 Claude ACP v1。浏览器验证覆盖发送和转录，审批、取消、Diff、提交与清理通过本机 API 验证。

## 早期 Mock PoC

以下记录来自发布前的 Mock PoC。基线为 `876cf7e`，集成提交为 `484a768`（含 `a8fa7e0`），记录日期为 2026-12-11。

## 环境与阻塞证据

- Windows 11 Pro for Workstations `10.0.26300`；Node `24.16.0`、pnpm `9.15.0`、Git `2.56.1.windows.1`、Vitest `5.1.2`、ACP SDK `2.13.2`。
- `claude --version` 为 Claude Code `2.1.337`，`--help` 未列 ACP 入口；`codex --version` 为 Codex CLI `0.175.0`，`--help` 列出的是 Codex `app-server`，不是 ACP。PATH 和 npm 全局包中未找到这两者的 ACP 适配器，也未发现 Gemini CLI、OpenCode 或 Goose。
- 未安装或登录真实 Agent，未发出付费提示词、未访问账户凭据或现有 daemon 锁。仅使用临时测试用主目录、数据库、Git 仓库与 loopback 端口；桥接链路使用该次 daemon 生成的进程级 Token，未回显。

## 本轮可复核的观察

| 项目 | 已观察到的结果 | 复核入口 |
| --- | --- | --- |
| `initialize` / `session/new` / `session/prompt` | Mock 协商 ACP v1、生成 `mock-session-*`；真实 stdio 返回中文转录、工具调用/结果，任务进入 `READY_FOR_REVIEW`。错误启动清理子进程；原始 Agent stderr 不写到日志。 | `packages/velad/src/acp-agent.test.ts`、`packages/velad/src/runtime.test.ts` |
| `session/cancel` | 阻塞的 Mock turn 经实际通知返回 `cancelled`；正常 API 上活跃任务删除返回 409，取消后允许继续清理。空闲任务取消不会把任务改回 `WORKING`。 | `packages/velad/src/acp-agent.test.ts`、`packages/velad/src/teardown.test.ts` |
| 允许 / 拒绝 / 审计 | Mock 触发 ACP 审批；适配器验证允许与拒绝选项映射，`allow_session` 不传为 ACP `allow_always`。L1 审批写会话授权、记录用户决定，不改变全局策略。L3 硬拒绝仍给出命中规则和原因。`usage_ledger` 只建表。 | `packages/velad/src/acp-agent.test.ts`、`packages/velad/src/runtime.test.ts`、`packages/velad/src/policy.test.ts` |
| Git Diff / 本地提交 | 一次性仓库实际存在相对基线的已提交、暂存、未暂存、未追踪记录；API 验证了工作区真实 Diff 与本地提交。分支指向返回的 SHA，基线分支未被更新。这些修改由测试夹具产生，不是模型生成。 | `packages/velad/src/runtime.test.ts`、`packages/velad/src/teardown.test.ts` |
| Teardown | 占用端口时返回 409 并保留 slot；端口释放后停止 ACP。并发删除脏工作区返回 409 并保留目录，释放的 slot 可复用；保存后并发重试返回 204，分支与转录历史保留；目录在 Vela 之外被删除时清理仍可收敛。未使用 `taskkill /T` 或 Job Object 替代实现。 | `packages/velad/src/teardown.test.ts`、`packages/worktree-win/src/index.test.ts` |
| 配置信任 / 冻结 | `.vela.yaml` 和 `.vela.local.yaml` 的原始路径/内容参与哈希（包括当前解析器忽略的 `lifecycle` 等字段）；未信任或哈希变化时禁止创建可用任务，执行验收命令前再次核对哈希。1001 不加载仓库 `lifecycle`、`.vela/hooks/` 和第三方 `SKILL.md`，Vela 调用 Git 时也关闭隐式 Git hooks。外部 Agent 自带的扩展加载行为不由 Vela 控制，仍需逐 Agent 核验。 | `packages/worktree-win/src/config.test.ts`、`packages/velad/src/runtime.test.ts` |
| Token / Origin / 实际升级 | 构建产物由 daemon 托管后，页面加载即完成一次引导兑换，REST 与 WS 均通过；刷新与深链刷新各产生新的引导请求并重新连上。非法 Origin、跨站 `Sec-Fetch-Site`、伪造/缺失 Token 与重放均被拒绝；浏览器 URL、localStorage、sessionStorage、Cookie 中均无 Token；启动 stdout 不含 Token。 | 脚本化 HTTP/WS 证据（`scripts/accept-web-auth.mjs`）+ jsdom 单测；真实浏览器点击链路本轮未执行；`packages/velad/src/web.test.ts`、`packages/velad/src/websocket.test.ts` |
| CLI | 独立 `VELA_HOME` 测试 `start/status/stop`、异常锁与并发启动，不接触已有 daemon；只有一个实例取得锁，启动与状态输出不回显 Token。 | `packages/cli/src/index.test.ts` |

## 联调与发布边界

- 配置外部 Agent 的入口已按正式环境方式走通：用 `VELA_AGENT_COMMAND` / `VELA_AGENT_ARGS` 指向 ACP Mock，在同一 loopback 链路完成仓库注册、任务创建、提示词、流式事件、Diff/提交与 WS 同步；这只证明启动配置与整条管道，不是真实模型验收。
- 本地验证有两种同源方式：开发态用 `pnpm dev:web` 的 Vite 代理；验收构建产物时用 daemon 托管（见下节）。两者都让浏览器只协商 `vela`，Token 不进入 URL、日志或持久存储。
- 1001 新增了**本机验收用**的静态托管（`VELA_WEB_DIR`），但不含安装包、默认启动或版本化发布入口；正式 Web 发布仍归 1002。Windows Job Object、进程树回收与 20 轮 Windows 压测归 1003，是受管 Worktree 的正式发布门槛。
- 第三轮同步实施计划 §7.1 步骤 4：daemon stdout 为 `{pid, port}`，不回显 Token；Token 仅由本机客户端从本次 daemon 的锁文件取得。详设 §0.2 与 §4.2 的清理先后顺序也应对齐：直接子进程停止、确认端口可用、释放 slot 后执行不带 `--force` 的 Git 清理；清理失败保留现场和历史。

## 生产构建的同源托管与浏览器授权交换

**实测命令（PowerShell，仓库根目录）**

```powershell
pnpm --filter @vela/web build
$env:VELA_WEB_DIR = "$PWD\apps\web\dist"
pnpm dev:velad
# 浏览器打开 http://127.0.0.1:47810/；未设置 VELA_WEB_DIR 时保持原 API-only 行为
```

`VELA_WEB_DIR` 必须是绝对路径且包含 `index.html`；路径不存在时 daemon 启动失败并报错。静态路由只服务 GET/HEAD，未命中的无扩展名路径回退 `index.html`（客户端深链刷新不 404），缺失的带扩展名资源仍返回 404；`/api` 与 `/ws` 不参与静态回退。路径解析拒绝 `..`、编码穿越和指向目录外的符号链接。`/assets/**` 带一年 immutable 缓存，`index.html` 为 `no-store` 并附加 `X-Frame-Options: DENY`。

**授权交换取舍**：不使用 Cookie，也不使用 URL fragment。daemon 每次返回 `index.html` 时注入一个新的 192-bit 单次引导码（`<meta name="vela-bootstrap">`，60 秒有效、最多 512 条、用过即删）；页面启动时读取并立即从 DOM 移除，向 `POST /api/v1/bootstrap` 兑换本次 daemon 的 Token，只保存在模块内存。兑换要求 loopback `Origin`，若浏览器提供 `Sec-Fetch-Site` 则必须是 `same-origin`；静态响应不返回 CORS 头，避免本地其他端口页面跨源读取引导码。因为 Token 不落 Cookie，状态变更请求没有 Cookie CSRF 面；REST 仍是 `X-Vela-Token`，WS 仍是 `vela` + `token.<token>`，形状不变。重放旧引导码返回 401；刷新会拿到新码，因此无需用户复制 Token。威胁模型仍是“同用户本机进程可读锁文件”，引导机制不降低该既有边界。

**证据形态**：脚本化 HTTP/WS 证据（`scripts/accept-web-auth.mjs`，12/12 检查通过）+ jsdom 单测，覆盖引导兑换、REST/WS 鉴权、Token 不外露与刷新重连；真实浏览器点击链路本轮未执行。早前曾手工用 Windows Chromium 观察首屏与刷新，但未留存截图或录屏，因此不作为可附证据。**仍不是真实 ACP Agent 验收。**

## Node 与依赖对齐

`vitest@5.1.2` 要求 `^22.12.0 || ^24.0.0 || >=26.0.0`，`node:sqlite` 从 Node 22.13 起不再需要实验标志，原 `engines: >=22.0.0` 与事实不符。选择把仅用于测试的 `jsdom` 降到 `26.1.0`（`>=18`）、`eslint` 降到 `9.39.5`（`>=21.1`），并将根 `engines` 改为 `^22.13.0 || ^24.0.0 || >=26.0.0`；`main` 的 CI 使用浮动的 `node-version: 22`，会解析到满足该范围的 22.x，无需改动。若后续把 CI 固定到具体小版本，应写 `22.13.0` 或更高。

## 真实 Agent 复验步骤

提供已安装、获准使用且可发出 ACP 审批的 Agent 后，在同样隔离的一次性 Git 仓库中，用 `VELA_AGENT_COMMAND` 指定其可执行入口（Windows 可使用 `.exe`，或 `node` 加绝对脚本路径），`VELA_AGENT_ARGS` 传 JSON 字符串数组；若 Agent 要求额外环境配置，用 `VELA_AGENT_ENV` 传 JSON 字符串映射，不记录值。按 [实施计划 §7.1](archive/legacy/plan/vela-v0.1.1001-implementation-plan.md) 采集实际版本、ACP 协议和能力、建会话与中文转录、允许和拒绝、任务取消、Agent 产生的 Git Diff 以及 Worktree 分支上的本地提交。记录审批规则和无项目级规则时的结果。Windows 受管 Worktree 的正式发布验收见 [v0.1.1003](roadmap/v0.1.1003.md)。
