# ARCHITECTURE.md — Vela 工作区

> **定位**：定义 Vela 当前 Cargo 工作区边界、依赖拓扑与核心运行链路。版本范围和验收口径以 `ROADMAP.md`、`openspec/specs/` 与 `docs/roadmap/` 为准。

## 1. 工作区边界

```
vela/
├── apps/
│   ├── desktop/                # Tauri 2 桌面壳，package/bin 名为 vela-desktop
│   ├── web/                    # React + TypeScript + Tailwind CSS + shadcn/ui + Motion
│   └── native/                 # GPUI 参考实现，暂不进入默认构建
├── crates/
│   ├── vela-core/              # SQLite、事件流、Worktree、审批、内置内核、ACP/MCP、WSL 桥接
│   └── vela-native/            # Windows Job Object、凭据管理器、ConPTY 终端与 doctor helper
└── tools/
    └── xtask/                  # 发布打包、文档断链与预览烟雾检查
```

`v0.1.1001`–`v0.1.1002` 的 Web 基线与 `v0.1.1003`–`v0.1.1008` 的 GPUI 主线由 Git 历史保留；当前桌面主线为 Tauri 2 + React，Rust 核心不变。

## 2. 依赖拓扑

```mermaid
flowchart TD
  desktop["apps/desktop (Tauri 2, vela-desktop.exe)"] --> core["crates/vela-core"]
  web["apps/web (React, Vite dist)"] -->|Tauri IPC| desktop
  core -. 启动受管子进程 .-> helper["crates/vela-native (vela-native.exe)"]
  core --> sqlite["SQLite WAL"]
  core --> git["Git Worktree"]
  core --> agents["内置内核 / 外部 ACP"]
  core --> mcp["外部 MCP"]
  xtask["tools/xtask"] -. 发布与校验 .-> desktop
  xtask -. 发布与校验 .-> core
```

**四条依赖红线**：

1. **界面只消费归一化事件**：`apps/web` 只能通过 `apps/desktop` 暴露的 Tauri 命令读取 `crates/vela-core` 的状态与 `events.seq` 投影任务，不得解析 ACP v1/v2 原始报文，不得直接打开 SQLite 或操作 Worktree。
2. **核心拥有状态真相源**：任务生命周期、策略审批、会话授权、事件账本、Checkpoint、Verify 与 Artifact 都由 `crates/vela-core` 统一落盘和校验。
3. **Windows 平台脏活集中**：Job Object 进程树回收、Credential Manager 与 ConPTY 终端封装在 `crates/vela-native`；业务代码不得散落平台补丁或绕过 helper 直接启动受管子进程。
4. **外部 Agent 走标准协议**：自研内核与外部 ACP Agent 通过同一事件与审批语义进入核心，不直接读写 Vela 数据库或 Worktree 生命周期。

## 3. 核心运行链路

### 链路 A：创建任务 → 审批 → 审查回传

1. React 界面经 Tauri 命令调用 `crates/vela-core` 创建任务；核心分配 Worktree/端口槽位并持久化任务状态。
2. 核心通过内置内核或外部 ACP 启动 Agent；Windows 受管子进程统一经 `vela-native.exe` 建立 Job Object。
3. 工具执行前由 Policy Evaluator 判定；`Ask` / `Deny` 必须携带命中规则名与原因，`operator_policies` 与 `session_grants` 物理分表。
4. 人类审批、Diff 批注或验收指令回到核心；核心把指令回传 Agent，并将全部变化写入归一化事件。

### 链路 B：断线恢复与崩溃重启

1. 事件按单调 `events.seq` 写入 SQLite WAL；界面以游标增量同步，不在内存里维护第二套任务真相。
2. 核心重启后对账 Worktree、休眠/归档与中断会话；`kernel.interrupt` 等语义事件让界面明确展示中断原因。
3. 未确认交接不会自动重发；恢复流程以落盘状态和 Git Worktree 为准，不依赖 ACP 客户端文件回调。

## 4. 维护工具

`tools/xtask` 只服务于仓库维护与发布，不进入产品运行包：

- `cargo run --locked -p xtask -- check-docs-links`
- `cargo run --locked -p xtask -- smoke-native-preview <folder>`
- `cargo run --locked -p xtask -- build-portable --label <label>`
