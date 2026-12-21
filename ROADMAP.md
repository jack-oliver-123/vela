# ROADMAP.md — Vela 版本规划索引（`v0.1.xxxx`）

> 版本号采用 `MAJOR.MINOR.xxxx`（4 位无前导零递增）。各版本的范围与验收标准见下表。
>
> **规划真相源**：需求与验收以 `openspec/specs/` 为唯一真相源，规划文档使用 OpenSpec 四件套（`proposal` / `specs` / `design` / `tasks`）。本表只负责版本轴与缺口排期。
>
> 当前桌面主线为 **Tauri 2 + React**：`apps/desktop`（Tauri 2 外壳）+ `apps/web`（React + TypeScript + Tailwind CSS + shadcn/ui + Motion），核心继续使用 `crates/vela-core`，Node/pnpm 只作为构建工具。按现行 [AGENTS.md §3](AGENTS.md)，Windows 受管 Worktree 必须绑定 Windows Job Object 回收进程树；候选包未完成正式发布验收前，不宣称满足正式发布门槛。

## 后续版本统一约束

- 桌面界面统一使用 `apps/desktop`（Tauri 2）与 `apps/web`（React），任务状态统一来自 `crates/vela-core` 的归一化事件。
- 1006 起每个版本的需求与验收写入 OpenSpec change，归档后沉淀为 `openspec/specs/<capability>/spec.md`；`docs/roadmap/` 只记录版本目标、承接缺口与边界。
- 每版开工前按 [AGENTS.md §3.6](AGENTS.md) 先检索现成实现；检索关键词、候选项目与不采用原因写入对应 change 的 `design.md`。
- AgentHarness 相关版本（1009–1018、1022）的开源参考只吸收机制、不复用代码或运行时；候选、许可证、固定 SHA 与版本落位见 [开源 AgentHarness 调研](docs/agent-harness-evaluation.md)，开工前重新核验。
- 1004 先收口 1003 遗留的系统托盘、Toast、全局热键、任务栏角标和外部 ACP 适配器，再扩展并行编排。
- Windows 子进程必须经过 `vela-native.exe` Job Object 启动器；清理前验证进程、端口和工作树均已释放。
- 每版都区分“自动化通过”“本机实测通过”和“未验证”，不以构建通过或 Mock 结果替代真实 ACP、性能与恢复验收。

| 版本 | 主题 | 状态 | 详细规划路径 |
| :--- | :--- | :--- | :--- |
| **`v0.1.1009`** | 工具系统与内置命令框架 | `已合入 main`（2026-12-18，#76–#79；OpenSpec 已归档，Windows 真机验收未验证） | [v0.1.1009](docs/roadmap/v0.1.1009.md) |
| **`v0.1.1010`** | 权限系统：工具层审批门禁 | `已合入 main`（2026-12-21，#199；OpenSpec 已归档，Windows CI 验收通过） | [v0.1.1010](docs/roadmap/v0.1.1010.md) |
| **`v0.1.1011`** | 记忆系统与 Skill 系统 | `远期规划，DoD 待定` | [v0.1.1011](docs/roadmap/v0.1.1011.md) |
| **`v0.1.1012`** | Hook 系统：全事件类型 | `远期规划，DoD 待定` | [v0.1.1012](docs/roadmap/v0.1.1012.md) |
| **`v0.1.1013`** | SubAgent | `远期规划，DoD 待定` | [v0.1.1013](docs/roadmap/v0.1.1013.md) |
| **`v0.1.1014`** | AgentsTeams 与 MCP 协议 | `远期规划，DoD 待定` | [v0.1.1014](docs/roadmap/v0.1.1014.md) |
| **`v0.1.1015`** | Worktree 深化 | `远期规划，DoD 待定` | [v0.1.1015](docs/roadmap/v0.1.1015.md) |
| **`v0.1.1016`** | 技能库与跨 Agent 协作 | `远期规划，DoD 待定` | [v0.1.1016](docs/roadmap/v0.1.1016.md) |
| **`v0.1.1017`** | 自动技能沉淀与持续进化 | `远期规划，DoD 待定` | [v0.1.1017](docs/roadmap/v0.1.1017.md) |
| **`v0.1.1018`** | 可视化工作流图谱与自主循环 | `远期规划，DoD 待定` | [v0.1.1018](docs/roadmap/v0.1.1018.md) |
| **`v0.1.1019`** | 图表与公式在文档内成图 | `远期规划，DoD 待定` | [v0.1.1019](docs/roadmap/v0.1.1019.md) |
| **`v0.1.1020`** | Design Mode 点选元素回传样式建议 | `远期规划，DoD 待定` | [v0.1.1020](docs/roadmap/v0.1.1020.md) |
| **`v0.1.1021`** | 证据规模：索引、缩略图与传输换代 | `远期规划，DoD 待定` | [v0.1.1021](docs/roadmap/v0.1.1021.md) |
| **`v0.1.1022`** | AgentHarness 内核深化：计划模式、上下文账本与循环检测 | `远期规划，DoD 待定` | [v0.1.1022](docs/roadmap/v0.1.1022.md) |

## 未排期缺口

以下条目在 v0.1.1001–1005 中未核验，且不归属 1006–1021 的任何一条主线，需要单独排期或明确废弃：

- **系统托盘 / Windows Toast / 全局热键 / 任务栏角标实机验收**：Tauri 外壳已补托盘、关闭隐藏与单实例；缺的是「托盘隐藏后制造流式输出与待审事件、重开窗口按 `events.seq` 零丢失」的实测与视觉验收。不绑定证据台主线，单列待排。
- **后台定时例程 Automations**：每日 PR 预审、依赖巡检并汇入 `Today`。依赖交付闭环的真实远端验收，暂不排期。
- **真实远端交付**：Push 与创建 PR/MR 在真实 GitHub / GitLab 上的验收，以及凭据链（v0.1.1005 未勾项，仅本地裸仓库验证了失败重试）。
- **可选 Herdr Core 只读观察 PoC**：v0.1.1002 未开展，已并入下文「外部项目复用」重新排期。

## 外部项目复用

- **[herdr-core](https://github.com/jack-oliver-123/herdr-core)**：终端层可外包，ACP 层不换。语义对齐进 [v0.1.1016](docs/roadmap/v0.1.1016.md)（零依赖），终端层评估与只读接入进 [v0.1.1018](docs/roadmap/v0.1.1018.md) 前置。结论、四条可测指标与硬约束见 [herdr-core 接入评估](docs/herdr-core-evaluation.md)。
- **已排除的接法**：crate 依赖（`publish = false`、锁死依赖、vendored libghostty 需 Zig 构建）；整体替换终端与 ACP（破审批分表、`events.seq` 与 `Ask`/`Deny` 透传三条红线）。
- **[openteams](https://github.com/openteams-lab/openteams)**（Apache-2.0）：工作流模型参考，代码不复用。技术栈为 Tauri + React + React Flow，与当前桌面主线同源；四项机制（每节点预算分配、reviewer 循环不变式、节点跳过、prompt 安全）已补入 [v0.1.1018](docs/roadmap/v0.1.1018.md)，检索记录见 [workflow-canvas-evaluation](docs/workflow-canvas-evaluation.md)。
- **开源 AgentHarness（Codex / OpenCode / Goose / Crush / Gemini CLI / Pi / oh-my-pi / DeepAgents / mini-swe-agent）**：只借鉴机制，不复用代码或运行时（Rust 应用内 crate 无独立库 API；Go/Python/Node/Bun 运行时与栈锁定冲突；Crush 为 FSL 许可；oh-my-pi 的 Rust 部分是 Bun N-API addon）。调研、许可证与固定 SHA 见 [agent-harness-evaluation](docs/agent-harness-evaluation.md)，落位见 [v0.1.1011](docs/roadmap/v0.1.1011.md)–[v0.1.1018](docs/roadmap/v0.1.1018.md) 与 [v0.1.1022](docs/roadmap/v0.1.1022.md)。
- 重启该议题时按 [AGENTS.md §3.6](AGENTS.md) 重新检索；fork `master` 当前为 `2df14d7`，不等于候选 `d214843`，任何接入都需先固定到具体提交 SHA。

## 规划真相源

```
  openspec/specs/<capability>/spec.md   能力基线与验收场景（唯一真相源）
  openspec/changes/<change>/            进行中的变更：proposal / specs / design / tasks
  docs/roadmap/v0.1.xxxx.md             版本目标、承接缺口与边界
  docs/herdr-core-evaluation.md         外部项目复用评估（herdr-core）
  docs/workflow-canvas-evaluation.md    外部项目复用评估（可视化工作流画布）
  docs/agent-harness-evaluation.md      开源 AgentHarness 调研与版本落位
```
