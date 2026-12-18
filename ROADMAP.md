# ROADMAP.md — Vela 版本规划索引（`v0.1.xxxx`）

> 版本号采用 `MAJOR.MINOR.xxxx`（4 位无前导零递增）。各版本的范围与验收标准见下表。
>
> **规划真相源**：从本次迁移起，需求与验收以 `openspec/specs/` 为唯一真相源，规划文档使用 OpenSpec 四件套（`proposal` / `specs` / `design` / `tasks`）。v0.1.1001–1005 的历史三件套（PRD / 详细设计 / 实施计划）已归档到 `docs/archive/legacy/`，仅作历史记录，不再演进。本表只负责版本轴与缺口排期。
>
> `v0.1.1001` 和 `v0.1.1002` 是 Web MVP 历史基线；`v0.1.1003`–`v0.1.1008` 为 GPUI 原生桌面阶段。当前执行 **Tauri 2 + React 桌面外壳迁移**（`openspec/changes/tauri-react-desktop-shell/`）：桌面界面改用 `apps/desktop`（Tauri 2）+ `apps/web`（React + TypeScript + Tailwind CSS + shadcn/ui + Motion），核心继续使用 `crates/vela-core`，Node/pnpm 只作为构建工具。按现行 [AGENTS.md §3](AGENTS.md)，Windows 受管 Worktree 必须绑定 Windows Job Object 回收进程树；候选包未完成正式发布验收前，不宣称满足正式发布门槛。

## 后续版本统一约束

- 桌面界面统一使用 `apps/desktop`（Tauri 2）与 `apps/web`（React），任务状态统一来自 `crates/vela-core` 的归一化事件；`apps/native`（GPUI）暂留作对照，不进入默认构建。
- 1006 起每个版本的需求与验收写入 OpenSpec change，归档后沉淀为 `openspec/specs/<capability>/spec.md`；`docs/roadmap/` 只记录版本目标、承接缺口与边界。
- 每版开工前按 [AGENTS.md §3.6](AGENTS.md) 先检索现成实现；检索关键词、候选项目与不采用原因写入对应 change 的 `design.md`。
- 1004 先收口 1003 遗留的系统托盘、Toast、全局热键、任务栏角标和外部 ACP 适配器，再扩展并行编排。
- Windows 子进程必须经过 `vela-native.exe` Job Object 启动器；清理前验证进程、端口和工作树均已释放。
- 每版都区分“自动化通过”“本机实测通过”和“未验证”，不以构建通过或 Mock 结果替代真实 ACP、性能与恢复验收。

| 版本 | 主题 | 状态 | 详细规划路径 |
| :--- | :--- | :--- | :--- |
| **`v0.1.1001`** | Windows Web MVP | `开发者预览已发布` | [v0.1.1001](docs/roadmap/v0.1.1001.md) |
| **`v0.1.1002`** | 完整 Web 闭环与可选 Herdr Core PoC | `本地实现与验收完成` | [v0.1.1002](docs/roadmap/v0.1.1002.md) |
| **`v0.1.1003`** | 全栈 Rust 原生桌面与 Windows 加固 | [原生预览版已发布](https://github.com/jack-oliver-123/vela/releases/tag/v0.1.1003-native-preview.1) | [v0.1.1003](docs/roadmap/v0.1.1003.md) |
| **`v0.1.1004`** | 原生多任务与 ACP 生态 | [原生预览版已发布](https://github.com/jack-oliver-123/vela/releases/tag/v0.1.1004-native-preview.1) | [v0.1.1004](docs/roadmap/v0.1.1004.md) |
| **`v0.1.1005`** | WSL 原生核心与质量闭环 | [原生预览版已发布](https://github.com/jack-oliver-123/vela/releases/tag/v0.1.1005-native-preview.1)（2 项 DoD 未核验，见[发布说明](docs/release/v0.1.1005-native-preview.1.md)） | [v0.1.1005](docs/roadmap/v0.1.1005.md) |
| **`v0.1.1006`** | 原生 Artifacts 证据台（文档阅读 + 截图相册） | [预览版已发布](https://github.com/jack-oliver-123/vela/releases/tag/v0.1.1006-native-preview.1)（14 项验收已以无头测试补齐；真实 DPI 截图、系统重启等边界见[发布说明](docs/release/v0.1.1006-native-preview.1.md)） | [v0.1.1006](docs/roadmap/v0.1.1006.md) |
| **`v0.1.1007`** | 内置内核工具面 → 对外 MCP → DAG | [原生预览版已发布](https://github.com/jack-oliver-123/vela/releases/tag/v0.1.1007-native-preview.2)（I / A1 已归档；A2 已合入并发布 preview.2，6.1 真机待验、暂未归档，见[发布说明](docs/release/v0.1.1007-native-preview.2.md)；A3 待启动；B 待 1004 并发实机验收） | [v0.1.1007](docs/roadmap/v0.1.1007.md) |
| **`v0.1.1008`** | AgentHarness 内核：开口说话、系统提示词、上下文管理 | [原生预览版已发布](https://github.com/jack-oliver-123/vela/releases/tag/v0.1.1008-native-preview.1)（已归档 `v0-1-1008-agent-harness-hardening`；真实外部 LLM 20 turn KV-Cache 曲线与 Windows 11 真机视觉恢复待补测，见[发布说明](docs/release/v0.1.1008-native-preview.1.md)） | [v0.1.1008](docs/roadmap/v0.1.1008.md) |
| **`v0.1.1009`** | 工具系统与内置命令框架 | `实现中（分支未合并）`（OpenSpec `v0-1-1009-tool-system` 已建立；registry / commands / observability 三分支并行实现，均未合并，Windows 真机验收未验证） | [v0.1.1009](docs/roadmap/v0.1.1009.md) |
| **`v0.1.1010`** | 权限系统：工具层审批门禁 | `远期规划，DoD 待定` | [v0.1.1010](docs/roadmap/v0.1.1010.md) |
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

## AgentHarness 版本组（1008–1015）

2026-12-14 按用户规划插入。左侧 **Vela** 是自研 AgentHarness（`Screen::Vela` / `chat()`），右侧 **Agents** 才是 ACP 外部 Agent（`Screen::Agents` / `agents()`）。这组版本专门补强左侧 Harness，与右侧生态解耦。

**编号说明**：本组于 2026-12-14 插入时曾暂编为 1014–1021；2026-12-15 按实际执行顺序重排为 1008–1015，原 1008–1013 未开工项顺延为 1016–1021，使发布版本号严格单调递增。完整新旧对照与不可变历史归档映射见下文「版本号重排说明」。

**14 项能力的现状**（查代码核实，不是从零开始）：

| 能力 | 现状 | 归版 |
| :--- | :--- | :--- |
| 让 AI 开口说话 | 已有 chunk → `message.delta`（`kernel.rs:431`） | 1008 深化 |
| 让 Agent 自己干活 | 已有 turn 循环 + follow_up（`kernel.rs:384-403`） | 1008 深化 |
| 设计系统提示词 | 已有 `context_prefix` + `append_dynamic` | 1008 深化 |
| 上下文管理 | 已有 `TurnBudget` / `/compact` / `kernel.compacted` | 1008 深化 |
| 工具系统 | 已有 4 个文件工具 + 1007 轨道 I 的 6 个 `vela_*` | 1009 扩展 |
| 内置命令框架 | 已有 `/status` `/compact` `/mcp`（`kernel.rs:726-740`） | 1009 扩展 |
| 权限系统 | 已有分表 + L3 重查；工具层门禁欠账 | 1010 补齐 |
| 记忆系统 | 已有双层 memory + INDEX.md（`personal.rs`） | 1011 深化 |
| Skill 系统 | 无；已定真相源 `~/.vela/skills/` | 1011 新建 |
| Hook 系统 | 仅 `PreTaskExec` / `PostTaskExec` | 1012 扩展 |
| SubAgent | 无 | 1013 新建 |
| AgentsTeams | 无 | 1014 新建 |
| MCP 协议 | 仅客户端；Server 在 1007 轨道 A1 | 1014 补齐 |
| Worktree | 1004 已交付；DAG 在 1007 轨道 B | 1015 深化 |

**执行顺序**：1006 收口 → 1007（I / A1 已归档，A2 已合入并发布 preview.2）→ 1008（已归档并发布 preview.1）→ **Tauri 2 + React 桌面外壳迁移（前置变更，不占版本号）** → 1009 → 1010 → 1011 → 1012 → 1013 → 1014 → 1015 → 1016–1021 未开工项。1007 的 A3 按原顺序穿插，不与 1009–1015 并行（都碰 `Core`）。

## 版本号重排说明

### 2026-12-15 执行顺序单调化重排（1008–1021）

`v0.1.1001`–`v0.1.1007` 保持不变。为使规划与发布版本号严格按执行顺序单调递增，将先执行的 AgentHarness 组（原 `1014–1021`）重编号为 `1008–1015`，原未开工项（原 `1008–1013`）顺延为 `1016–1021`：

| 旧号 | 新号 | 主题 | 详细规划 |
| :--- | :--- | :--- | :--- |
| `v0.1.1014` | **`v0.1.1008`** | AgentHarness 内核：开口说话、系统提示词、上下文管理 | [v0.1.1008](docs/roadmap/v0.1.1008.md) |
| `v0.1.1015` | **`v0.1.1009`** | 工具系统与内置命令框架 | [v0.1.1009](docs/roadmap/v0.1.1009.md) |
| `v0.1.1016` | **`v0.1.1010`** | 权限系统：工具层审批门禁 | [v0.1.1010](docs/roadmap/v0.1.1010.md) |
| `v0.1.1017` | **`v0.1.1011`** | 记忆系统与 Skill 系统 | [v0.1.1011](docs/roadmap/v0.1.1011.md) |
| `v0.1.1018` | **`v0.1.1012`** | Hook 系统：全事件类型 | [v0.1.1012](docs/roadmap/v0.1.1012.md) |
| `v0.1.1019` | **`v0.1.1013`** | SubAgent | [v0.1.1013](docs/roadmap/v0.1.1013.md) |
| `v0.1.1020` | **`v0.1.1014`** | AgentsTeams 与 MCP 协议 | [v0.1.1014](docs/roadmap/v0.1.1014.md) |
| `v0.1.1021` | **`v0.1.1015`** | Worktree 深化 | [v0.1.1015](docs/roadmap/v0.1.1015.md) |
| `v0.1.1008` | **`v0.1.1016`** | 技能库与跨 Agent 协作 | [v0.1.1016](docs/roadmap/v0.1.1016.md) |
| `v0.1.1009` | **`v0.1.1017`** | 自动技能沉淀与持续进化 | [v0.1.1017](docs/roadmap/v0.1.1017.md) |
| `v0.1.1010` | **`v0.1.1018`** | 可视化工作流图谱与自主循环 | [v0.1.1018](docs/roadmap/v0.1.1018.md) |
| `v0.1.1011` | **`v0.1.1019`** | 图表与公式在文档内成图 | [v0.1.1019](docs/roadmap/v0.1.1019.md) |
| `v0.1.1012` | **`v0.1.1020`** | Design Mode 点选元素回传样式建议 | [v0.1.1020](docs/roadmap/v0.1.1020.md) |
| `v0.1.1013` | **`v0.1.1021`** | 证据规模：索引、缩略图与传输换代 | [v0.1.1021](docs/roadmap/v0.1.1021.md) |

**不可变历史记录兜底说明**：已发布说明（`docs/release/v0.1.1006-native-preview.1.md`、`docs/release/v0.1.1007-native-preview.1.md`）与已归档变更（`openspec/changes/archive/2026-12-15-v0-1-1006-artifact-canvas/`、`openspec/changes/archive/2026-12-15-v0-1-1007-agent-tooling/`）作为历史快照保留原文不改写，其中出现的旧编号 `1010` / `1011` / `1012` / `1013` 均按上表对应现行 `1018` / `1019` / `1020` / `1021`（且均为纯文本编号引用，无相对链接断链）。既有能力基线 `openspec/specs/evidence-canvas/spec.md` 与源码 `apps/native/src/ui.rs` 中的对应编号已同步更新为 `v0.1.1021` 与 `v0.1.1019`。

### 原生线早期重排（Tauri 2 早期稿 → 现行）

早期规划稿（1003 仍为 Tauri 2 的时期）曾把 1006–1008 定为「高阶智能协调 / 自动技能沉淀 / 可视化工作流」。原生线落地及本次单调化重排后的对应关系：

| 早期稿 | 现行 | 重排理由 |
| :--- | :--- | :--- |
| `v0.1.1006` 高阶智能协调 | [v0.1.1007](docs/roadmap/v0.1.1007.md) 多 Worktree DAG 编排 | 同一能力，但必须先补 1004 的 3–5 并发验收 |
| `v0.1.1006`（画布类设想） | [v0.1.1006](docs/roadmap/v0.1.1006.md) 原生 Artifacts 证据台 | 画布是唯一不依赖并发改造的下一版候选，因此先做「读」的部分 |
| `v0.1.1007` 自动技能沉淀 | [v0.1.1017](docs/roadmap/v0.1.1017.md)（原 1009） | 蒸馏以统一技能库为前提，而技能库在 1016（原 1008） |
| `v0.1.1008` 可视化可编辑工作流 | [v0.1.1018](docs/roadmap/v0.1.1018.md) 可视化工作流图谱与自主循环（原 1010） | 工作流画布需先有 1017 的蒸馏数据；画布视口在 1018 自建，不依赖 1006 的文档阅读区。模型从「以循环为轴」改为「节点 + 边的有向图，`loop` 仅为节点之一」 |

原稿中的 `velad` / `@vue-flow/core` 技术口径自 v0.1.1003 起已失效：执行引擎与熔断器落在 `crates/vela-core`；画布原先落在 `apps/native`（GPUI），当前由 Tauri 2 + React 迁移承接。

相关能力进一步按**技术路线**拆版，不按「一个功能叫画布」打包：`v0.1.1006` 只做「读」，界面叫**证据台**（文档成文渲染 + 截图相册）；`v0.1.1018` 做「画」，也只有它叫**画布**（无限画布与图编辑）；`v0.1.1019` 做图表与公式成图，`v0.1.1020` 做 Design Mode 点选，`v0.1.1021` 做证据规模。四条路线各有独立技术决策与验收口径，合在同一个版本里会让 DoD 无法收口。

## 未排期缺口

以下条目在 v0.1.1001–1005 中未核验，且不归属 1006–1021 的任何一条主线，需要单独排期或明确废弃：

- **系统托盘 / Windows Toast / 全局热键 / 任务栏角标实机验收**：GPUI 时期实现位于 `apps/native/src/desktop.rs`，Tauri 外壳已补托盘、关闭隐藏与单实例；缺的是「托盘隐藏后制造流式输出与待审事件、重开窗口按 `events.seq` 零丢失」的实测与视觉验收。不绑定证据台主线，单列待排。
- **后台定时例程 Automations**：每日 PR 预审、依赖巡检并汇入 `Today`。依赖交付闭环的真实远端验收，暂不排期。
- **真实远端交付**：Push 与创建 PR/MR 在真实 GitHub / GitLab 上的验收，以及凭据链（v0.1.1005 未勾项，仅本地裸仓库验证了失败重试）。
- **可选 Herdr Core 只读观察 PoC**：v0.1.1002 未开展，已并入下文「外部项目复用」重新排期。
- **Web 线历史能力**：`web-workbench` 已冻结在 v0.1.1001–1002 行为（见 `openspec/specs/web-workbench/`），不再演进，不排期。

## 外部项目复用

- **[herdr-core](https://github.com/jack-oliver-123/herdr-core)**：终端层可外包，ACP 层不换。语义对齐进 [v0.1.1016](docs/roadmap/v0.1.1016.md)（零依赖），终端层评估与只读接入进 [v0.1.1018](docs/roadmap/v0.1.1018.md) 前置。结论、四条可测指标与硬约束见 [herdr-core 接入评估](docs/herdr-core-evaluation.md)。
- **已排除的接法**：crate 依赖（`publish = false`、锁死依赖、vendored libghostty 需 Zig 构建）；整体替换终端与 ACP（破审批分表、`events.seq` 与 `Ask`/`Deny` 透传三条红线）。
- **[openteams](https://github.com/openteams-lab/openteams)**（Apache-2.0）：工作流模型参考，代码不复用。技术栈为 Tauri + React + React Flow，与当前桌面主线同源；四项机制（每节点预算分配、reviewer 循环不变式、节点跳过、prompt 安全）已补入 [v0.1.1018](docs/roadmap/v0.1.1018.md)，检索记录见 [workflow-canvas-evaluation](docs/workflow-canvas-evaluation.md)。
- 重启该议题时按 [AGENTS.md §3.6](AGENTS.md) 重新检索；fork `master` 当前为 `2df14d7`，不等于候选 `d214843`，任何接入都需先固定到具体提交 SHA。

## 规划真相源

```
  openspec/specs/<capability>/spec.md   能力基线与验收场景（唯一真相源）
  openspec/changes/<change>/            进行中的变更：proposal / specs / design / tasks
  openspec/changes/archive/             已归档变更（含 v0.1.1001–1005 五份）
  docs/roadmap/v0.1.xxxx.md             版本目标、承接缺口与边界
  docs/release/                         发布说明与实测证据
  docs/herdr-core-evaluation.md         外部项目复用评估（herdr-core）
  docs/workflow-canvas-evaluation.md    外部项目复用评估（可视化工作流画布）
  docs/archive/legacy/                  v0.1.1001–1005 历史三件套（冻结）
```

历史三件套与 OpenSpec 的对应关系：`proposal` 来自该版 roadmap 目标与发布结论，`specs/` 只收已核验能力（未核验项留在 proposal 与版本缺口），`design.md` 来自详细设计的关键决策，`tasks.md` 保留 roadmap 的勾选状态作为证据。
