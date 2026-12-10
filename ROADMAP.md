# ROADMAP.md — Vela 分版本演进路线（V0.1 → V1.0）

> **拆版核心原则**：
>
> 1. **每个版本都是独立可用的日常工具**，绝不写“半成品大杂烩”。
>
> 2. **先借外部 ACP 跑通全链路，再做自研内核**：V0.1 砍掉 Tauri 桌面壳、WSL 双守护与自研 LLM 循环，用最快速度做出能真正写代码、审 Diff、回滚的 Web 版闭环，并用 Vela V0.1 自己辅助开发 V0.2。
>
> 3. **严格控制单版本风险面**：把平台难题（Windows Worktree → 自研内核 → Tauri/WSL → 高阶多 Agent 协调）分散到四个版本逐个击破。

## 版本号规范（`MAJOR.MINOR.xxxx`）

为兼顾高频迭代与 `package.json` / `Cargo.toml` / Tauri 2 自动更新器的严格 SemVer 校验（**禁止前导零**，如 `0.1.0001` 会被 npm/Cargo 判非法），Vela 统一采用 **`MAJOR.MINOR.xxxx`** 三段式版本：

* **第一段 `MAJOR`**：架构代际（`0` 为公开/自用演进期，`1` 为完整体正式版）。

* **第二段 `MINOR`**：对应本路线图的四大里程碑阶段（`0.1.xxxx` 最小闭环、`0.2.xxxx` 双引擎、`0.3.xxxx` 桌面与 WSL、`1.0.xxxx` 完整体），阶段内高频发版不抬升前两位。

* **第三段 `xxxx`（4 位无前导零整数）**：推荐二选一固定下来：

  * **构建序数（推荐高频日更）**：从 `1001` 起步单调递增（如 `0.1.1001`、`0.1.1002`），每阶段清零重置回 `1001`（如进入 V0.2 为 `0.2.1001`），永远 4 位、严格递增、全工具链 100% 合法。

  * **年月编码（`YYMM`）**：如 `0.1.2612`、`0.2.2701`，同月多次热修加预发布后缀 `0.1.2612-1`。

## 版本总览对比

| 维度 | **V0.1（最小可用闭环）** | **V0.2（双引擎与并行编排）** | **V0.3（桌面原生与质量闭环）** | **V1.0（智能协调完整体）** | 
| ----- | ----- | ----- | ----- | ----- | 
| **形态与平台** | Windows 本地 + **浏览器 Web 版** | Windows 本地 + 浏览器 Web 版 | **Tauri 2 桌面端 + WSL 双环境** | Windows 11 桌面 + WSL 完整体 | 
| **Agent 引擎** | 仅接入 **1 个外部 ACP Agent** | 上线 **自研 Vela Agent** + 多外部 ACP | 双引擎稳定 + API Key 系统加密存储 | 同任务 Handoff 接力 + 多模型竞速 | 
| **工作区能力** | Worktree/Local + Junction + 端口 + 强杀 | 多 Worktree 并发 + 休眠（Sleep/Wake） | WSL 原生 `velad` + 合并前语义冲突检查 | 跨 Worktree 变更广播 + WIP 软限流 | 
| **核心 UI** | 单侧栏 + 对话流 + 审批卡 + 双栏 Diff 批注 | \`Vela | Agents\` 双模式 + Mission Control 看板 | 系统托盘/Toast + `Verify` 证据截图 + 深色模式 | 
| **上下文与生态** | 仓库 `AGENTS.md` + Checkpoint 回滚 | 统一 MCP（Serena/Playwright）+ 三层压缩 + `/status` `/compact` | Markdown 双层记忆库 + `.vela/hooks/` + 成本账本 | 三段式 Spec DAG 并行派发 + Automations | 

## V0.1 — 最小可用闭环（先跑通“能用 Vela 写代码”）

**核心目标**：在 Windows 本机浏览器里，用 1 个外部 ACP Agent 跑通“隔离改代码 → 审批拦截 → 审 Diff 写批注回传 → 出错一键回滚”。

### 本版必做（In Scope）

* **底座（`protocol` + `worktree-win` + `velad`）**：

  * 本地 `velad`（Fastify + SQLite WAL + 锁文件防双开 + `X-Vela-Token` 鉴权）。

  * `Worktree / Local` 双执行模式、短路径 `%USERPROFILE%\.vela\wt\<id>`、`.vela.yaml` 基础版（`sharedDirectories` Junction + `copyFiles` + 槽位端口）。

  * Windows Job Object 进程树强回收（防 `EBUSY`）、隐藏 Git Checkpoint 快照与一键回滚、三态合并 Diff。

* **单引擎 ACP + 安全红线**：

  * 跑通 1 个外部 ACP Agent（如 Claude Agent 或 Gemini CLI）+ 归一化 9 类事件流 + WebSocket `after_seq` 续传。

  * Policy Evaluator 四级裁决（`operator_policies` 与 `session_grants` 物理分表、反静默拦截）+ 外部仓库首次信任门禁。

* **极简前端（`apps/web`）**：

  * Vue 3 + `shadcn-vue` + `DESIGN.md` 纸感浅色风格：单侧栏可收起、无边框内联工具折叠、暖奶油审批卡、双栏 `对话 + Diff`、行级批注打包回传、`Open in IDE`。

### 本版明确不做（Out of Scope）

* 不做自研 Vela Agent、不做 Tauri 2 桌面壳、不做 WSL 双环境、不做 Mission Control 宽屏看板、不做 MCP Client、不做自动化验收自愈。

### V0.1 验收标准（DoD）

1. 在真实 Java/Spring + Vue/Vite 仓库用外部 ACP Agent 跑完 1 个完整功能开发，端口不冲突、删 Worktree 零 `EBUSY`。

2. L3 红线操作必然硬拦截并弹窗说明原因；行级 Diff 批注可打包驱动 Agent 二次修改；任意轮次可一键回滚至 Checkpoint。

3. 刷新浏览器后台任务不断线且自动按 `after_seq` 补齐历史输出。

## V0.2 — 双引擎与并行编排（升级为真正的多任务 ADE）

**核心目标**：补齐自研 Vela Agent 内核与多任务宽屏控制台，支持 `Vela` 通用对话与 `Agents` 并行编码双模式。

### 核心增量

* **自研 Vela Agent 内核（`packages/vela-agent`）**：多厂商模型路由与热切换、推理强度调节、KV-Cache 双断点稳定前缀、源头限流 + 65% 批量 Tool-Result Clearing + 85% Compaction、`/status`（含缓存命中率）与 `/compact`、Windows Credential Manager 加密存 API Key。

* **多任务编排与看板**：`Vela | Agents` 双段切换、Mission Control 宽屏总览看板（顶部 `NEEDS YOU` 原地审批 + 下方 `WORKING` / `READY FOR REVIEW`）、支持 3–5 个 Worktree 并行与休眠（Sleep/Wake）、`Ctrl+K` 全局命令面板。

* **生态与验收底座**：统一 MCP Client（内置 **Serena MCP** / **Playwright MCP** 预置模板）、接入多个外部 ACP Agent、`.vela.yaml` 分级验收门禁（`fast / full` + `when` 路径过滤）、`vela doctor` 一键环境体检。

### V0.2 验收标准（DoD）

1. 同一界面无缝切换自研 Vela Agent 与至少 2 个外部 ACP Agent，`/status` 正常显示 KV-Cache 命中率。

2. 同时运行 3–5 个并发流式任务时前端滚动保持 60fps，可在总览看板原地完成审批。

## V0.3 — Windows 桌面原生、WSL 与质量闭环

**核心目标**：打磨成全天候主力桌面开发工具，补齐 WSL 混合环境、自动化验收自愈与个人记忆。

### 核心增量

* **桌面壳与 WSL（`apps/desktop` + `packages/cli`）**：Tauri 2 + WebView2 封装（Windows 11 无边框顶栏、系统托盘常驻、自动拉起保活 `velad`、原生 Toast 与角标、空载内存 `< 250MB`）；WSL 切换器与 WSL 原生文件系统内同源 `velad`。

* **质量与审查闭环**：验收失败自动提取摘要回喂 Agent 自愈、`.vela/hooks/` 确定性事件钩子（含 `PostTaskExec`）、`Verify` 面板挂载 `${VELA_ARTIFACTS_DIR}` 证据型产物（截图 + Console 报错摘要）、AI 只读预审导读、合并前临时集成区语义冲突检查。

* **个人化与成本控制**：Markdown-first 双层记忆库（含会话级开关与专属编辑面板）、Token 与成本账本（预算预警与熔断）、`Today` 动态流、深色模式。

## V1.0 — 高阶智能协调与生态完整体

**核心目标**：面向复杂大型需求的多 Agent 协同、可视化前端调优与后台自动化。

### 核心增量

* **Spec 驱动与并行派发**：可选三段式 Spec（`.vela/specs/`）及按依赖图（DAG）一键批量派发多 Worktree。

* **跨任务语义协调**：跨 Worktree 公共接口/迁移变更广播、WIP 在制品软限流、同任务跨 Agent 接力（Handoff）与多模型竞速（Multi-run）。

* **前端可视化交互**：按 Worktree 绑定内嵌预览与 **Design Mode**（点选 DOM 元素附带 HTML/CSS/局部截图直接回传 Agent 改样式）。

* **后台自动化**：定时例程 Automations（如每日 PR 预审、每周依赖巡检）并自动汇入 `Today`。