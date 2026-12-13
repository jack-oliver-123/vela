# ARCHITECTURE.md — Vela Monorepo 工程架构与 V0.1 实施切片

> **定位**：定义 Vela 的 `pnpm` Monorepo 包边界、严格单向依赖红线、核心运行链路与 V0.1 垂直切片研发顺序，确保单人开发与 AI Coding Agent 协作时不发生模块耦合、循环依赖或烂尾。

## 1. Monorepo 目录与包边界

```
vela/
├── AGENTS.md                   # 仓库工程宪法（常驻，≤150行）
├── DESIGN.md                   # 纸感极简设计系统契约（前端必读）
├── LESSONS.md                  # 活跃错题本（硬上限 15 条）
├── docs/
│   ├── vela-v0.1-prd.md        # V0.1 完整需求、NFR 与契约规范
│   ├── ARCHITECTURE.md         # 本文件
│   └── lessons-archive.md      # 历史冷归档复盘（不默认注入上下文）
├── apps/
│   ├── web/                    # Vue 3 + shadcn-vue + Tailwind 前端（浏览器与 Tauri 共用）
│   ├── native/                 # 1003 主线：GPUI Kit 原生桌面（首页/对话/Agents/Diff/Verify）
│   └── desktop/                # preview.1 历史 Tauri 对照，不是原生包运行依赖
├── crates/
│   └── vela-core/              # 1003 主线：Rust 进程内核心（SQLite/事件/Git Worktree/审批/验收）
└── packages/
    ├── protocol/               # 共享 TypeScript 类型：归一化事件、REST/WS 契约、状态机枚举
    ├── worktree-win/           # Git Worktree、Windows Directory Junction、Job Object 进程树回收、三态 Diff、Checkpoint
    ├── velad/                  # 本地无头守护进程：Fastify + SQLite WAL + Policy Evaluator + ACP 编排 + 端口槽位分配
    ├── vela-agent/             # 自研 Vela Agent 内核（标准 ACP 服务端）：多厂商路由、三层上下文治理、KV-Cache 前缀、MCP Client
    └── cli/                    # `vela` CLI：启动/停止 velad、WSL 桥接管理、`vela doctor` 一键体检

```

## 2. 严格单向依赖拓扑（防腐化红线）

```
flowchart TD
  desktop["apps/desktop (Tauri 2)"] --> web["apps/web (Vue 3 + shadcn-vue)"]
  native["apps/native (GPUI)"] --> core["crates/vela-core (Rust)"]
  core --> worktree
  core --> protocol
  web --> protocol["packages/protocol"]
  cli["packages/cli (vela / doctor)"] --> protocol
  cli --> velad["packages/velad (Daemon)"]
  cli -->|doctor| worktree
  velad --> protocol
  velad --> worktree["packages/worktree-win"]
  velad --> agent["packages/vela-agent (Built-in ACP)"]
  agent --> protocol

```

**四条依赖铁律**：

1. **`apps/web` 零系统耦合**：前端只能依赖 `packages/protocol`，严禁直接引用 Node API、SQLite、`@agentclientprotocol/sdk` 或任何本地文件路径逻辑；浏览器与 Tauri 桌面端完全复用同一套前端构建产物。

2. **`packages/vela-agent` 与 `velad` 解耦**：自研内核只实现标准 ACP 接口（可同进程直连也可独立子进程运行），不直接操作 `velad` 的 SQLite 数据库或 Worktree 生命周期，保证双引擎与外部 ACP Agent 100% 同等对待。

3. **`packages/worktree-win` 收敛全部平台脏活**：Windows 260 字符短路径、UTF-8 环境变量、Directory Junction 降级、Job Object 进程树强杀、CRLF/LF 处理全部封装在单一包内，业务层不得散落 `process.platform === 'win32'` 补丁。

4. **`packages/protocol` 零运行时重依赖**：只包含纯类型定义与轻量 Schema 校验，不引入数据库或网络框架。

## 3. 两条核心运行链路契约

### 链路 A：新建 Worktree 任务 → 审批拦截 → 审查回传

1. 前端调用 `velad` REST 创建任务 → `velad` 分配唯一槽位 `slot` 与空闲端口段（TCP 探测顺延），调用 `worktree-win` 异步创建短路径 Worktree（Junction 共享依赖 + 白名单拷贝配置）。

2. `velad` 拉起选定引擎（同进程 `vela-agent` 或外部 ACP 子进程），通过 `session/new` 传入绝对路径 `cwd`、共享 `mcpServers` 与 `AGENTS.md`。

3. 引擎执行工具前触发 `Policy Evaluator`：

   * L0 直接放行并落盘 `tool.call` / `tool.result` 事件（前端折叠为灰字行）。

   * L1/L2 写入 `permission.request` 事件并将任务置为 `NEEDS_YOU`，触发站内未读提醒与暖奶油审批卡片（V0.3 桌面端对应 Windows Toast 与角标）。

   * L3 直接落盘带规则名与原因的硬拦截事件，严禁静默卡死。

4. 人类审批或打包 Diff 行级批注提交后，`velad` 将指令回传给引擎并在每轮前通过 `worktree-win` 自动打隐藏 Checkpoint。

### 链路 B：窗口关闭重开与断线增量补齐

1. 关闭 Tauri 窗口只隐藏至托盘，保留 WebView2 与 WebSocket；退出桌面端或刷新浏览器时断开订阅。`velad` 与 ACP 子进程继续后台运行并将事件持续顺序写入 SQLite `events(seq)`。

2. 客户端重连后携带本地最后消费的 `last_seq` 订阅 `/ws?after_seq=<last_seq>`，`velad` 一次性补发断线期间的全部增量事件与当前挂起审批卡片，前端零丢消息无感恢复。

## 4. V0.1 垂直切片实施路线（防烂尾节奏）

按“每切一片都能真实跑通并验收”的原则，将 V0.1 拆分为 5 个顺序里程碑：

| 里程碑 | 核心交付范围 | 独立验收信号（跑通才进入下一阶段） | 
| ----- | ----- | ----- | 
| **M1 底座隔离** | `protocol` + `worktree-win` + `velad`（SQLite WAL + `.vela.yaml` 解析 + 槽位端口） | 通过 CLI 在真实 Java/TS 仓库并发起 3 个 Worktree，端口不撞、杀任务无 `EBUSY` 残留 | 
| **M2 ACP 编排与安全** | `velad` ACP v1/v2 Adapter + 归一化 `events(seq)` + Policy Evaluator + Checkpoint + 三态 Diff | 接入 1 个外部 ACP Agent，完整跑通流式输出、L1/L2 审批卡片、L3 硬拦截与一键回滚 | 
| **M3 纸感前端闭环** | `apps/web`（Vue 3 + `shadcn-vue` + `DESIGN.md`：单侧栏、对话流、工具折叠、审批卡、双栏 Diff 批注） | 浏览器内跑完“建任务 → 流式输出 → 审批 → 2 条 Diff 批注回传 → 验收提交”全闭环 |
| **M4 审查与交付闭环** | 三态 Diff、行级批注打包、Checkpoint 回滚、`fast / full` 验收面板、一键 Commit、`Open in IDE` | 在真实仓库完成“批注回传 → Agent 二次修改 → 验收通过 → 提交” |
| **M5 端到端验收与硬化** | 断线续传回归、L3 安全回归、20 轮建删零 `EBUSY`、性能与日志基线 | V0.1 DoD 全绿（`ROADMAP.md` 三条 + 工程基线） |

> **版本边界**：上表为早期切片。现行版本以 [路线图](../ROADMAP.md) 为准；Tauri 2 桌面端、Rust 原生加固和基础 `vela doctor` 属于 [v0.1.1003](roadmap/v0.1.1003.md)，不含 WSL 或自研内核。
