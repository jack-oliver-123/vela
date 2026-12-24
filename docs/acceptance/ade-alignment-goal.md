# Vela 本地 ADE 对齐目标

这是持续目标和验收账本，不表示启用了聊天客户端的原生 `/goal` 开关，也不表示已经对齐。范围是 **Vela 的 Windows-first 本地核心流程**，不是复制竞品全部功能、所有平台或云服务。以 [27 项对标账本](../ade-parity.md) 为逐项定位和更新依据（账本基线为 2026-12-24 远端 `main` 的 `91e0e35`，其文末历史批次计数仅为时点记录），不按功能名或绿测试条数宣布完成。

## 参考与当前缺口

| 参考能力 | Vela 当前证据 | 仍须实测 / 明确不纳入 |
| --- | --- | --- |
| [T3 Code 的线程和隔离工作树](https://t3.codes/docs/thread-sidebar)、[跨代理交接](https://t3.codes/docs/portable-handoffs) | 项目/会话、最近记录、队列、手工草稿交接，已有生产前端无头与部分真实 Git/SQLite 记录 | 当前 Windows 的 ACP 准入、中文流式和拒绝/批准后的真实 Diff、验收与提交未测；不宣称供应商内部会话恢复或跨机同步 |
| [Orca 的隔离工作树](https://orca.dev/docs/model/worktrees)、[任务编排](https://orca.dev/docs/cli/orchestration) | 依赖图、计划模板、离线调度重开、休眠/回收有独立本地证据；离线演练不会派发 | 当前 Windows 实机 3–5 工作树、Job Object 与 Mission Control 是后续生产编排门槛；生产主子任务自动派发未开启 |
| [Warp 的 Git 工作树](https://docs.warp.dev/code/git-worktrees/)和[本地代理并行](https://docs.warp.dev/guides/agent-workflows/how-to-run-multiple-ai-coding-agents/) | 检查点、审查草稿、验收证据、只读本地集成预检与公共 PR/CI 辅助已有范围受限的证据 | 真实 WebView2/ConPTY、系统托盘、真实 WSL 和外部 ACP 未验；Warp 云编排、移动端、Relay、自研编辑器/LSP、向量记忆明确不属本目标 |

## 当前优先顺序与完成标准

1. 准备[隔离 Windows ACP 入口](windows-live-acp.md)：默认只验证工具及适配器文件元数据/摘要；不跑适配器、probe 或模型。用 PowerShell 语法及 Linux 安全拒跑加 Rust 护栏单测留下证据，仍不等于跑过 Windows。
2. 另行获准后，在隔离 Windows runner 上用当时 SHA 和授权测试账号/额度，记录拒绝/批准、真实 Diff、验收、临时本地提交和清理。没有这些证据，各项保持未验。
3. 用[已有五工作树脚本](windows-worktree-orchestration.md)验证并行、端口/槽位和回收；再独立记录当前 Windows WebView2 前台证据。脚本写好、IPC 替身、历史 CI 或 Linux 编译不能替这些门槛打勾。

缺单独授权的隔离 runner、测试账号或限额时，停止真模型/系统验收，不动用户桌面，不自动运行 CI、推送、发版或打开生产派发。只继续可以用合成或临时本地环境独立证明的剩余链路；若下一步必须依赖该真实环境，则保留断点与未验项，不以新功能或反复空查填补缺证。

## 开源复用与学习分界

- **优先直接复用现有接口和工具。** 用 [ACP 的官方协议](https://agentclientprotocol.com/protocol/overview) 做连接契约；[Codex ACP 适配器上游](https://github.com/agentclientprotocol/codex-acp) 是候选，不再写重复的 Codex 包装层。核对的 [v2.16.1 GitHub release](https://github.com/agentclientprotocol/codex-acp/releases/tag/v2.16.1) 没有可直接下载的适配器二进制；[同版本 npm](https://www.npmjs.com/package/@agentclientprotocol/codex-acp/v/2.16.1) 是 Apache-2.0，入口为 `dist/index.js`。本轮的 Windows gate 只接受明确本地 `.exe`。以后如要采用 Node.js 启动该版本，需要分别固定运行时、适配器 JS 入口和已锁定的依赖，不能只核对 `node.exe` 的摘要。没有安装、启动或验收该适配器。
- **复用与 Vela 技术栈一致的原生测试入口。** 当前应用是 Tauri 2，可在获准的隔离 Windows 中候选使用 [Tauri 官方 WebDriver](https://tauri.app/develop/tests/webdriver/manual-setup/)（tauri-driver 和匹配的 Microsoft Edge WebDriver）。WebView2 实际运行仍要单独留证，不把它叫成 Linux Chromium 无头验收，也不接管用户桌面。
- **只借竞品架构，不照搬运行栈或授权。** 从 [T3 Code](https://github.com/pingdotgg/t3code) 学线程/工作树归属和显式交接，从 [Orca](https://github.com/stablyai/orca) 学把依赖、审批、执行尝试、恢复分开，从 [Emdash Classic](https://github.com/generalaction/emdash) 及 Warp 学并行任务、审查与交付闭环。保留现有 Rust/Tauri/React 与 SQLite，不引入 Electron、审批旁路或云编排，也不默认复用用户凭据。
