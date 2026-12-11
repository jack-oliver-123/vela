# Vela v0.1.1001 详细实施计划（Windows Web MVP）

**文档定位**：把 `docs/prd/vela-v0.1.1001-prd.md`、`docs/design/vela-v0.1.1001-detailed-design.md` 收敛为可执行、可验收的单人开发计划。

**口径**：本文 = **v0.1.1001 Windows Web MVP**，形态为 **Windows 本地 `velad` + 浏览器 Web 版**，仅接入 **1 个真实外部 ACP Agent**。完整 Web 闭环见 v0.1.1002，Rust 桌面壳与 Windows 原生加固见 v0.1.1003。

**上游基线**：`ROADMAP.md` 与 `docs/roadmap/v0.1.1001.md`–`v0.1.1006.md`（唯一事实源）、`docs/ARCHITECTURE.md`（包边界）、`DESIGN.md`（前端契约）、`AGENTS.md`（工程红线）。

## 版本范围与目标版本

本文只描述 **v0.1.1001（Windows Web MVP）**：在 Windows 本机浏览器中，用 1 个真实外部 ACP Agent 跑通“单仓 → 受管 Worktree → 提示词与转录 → 基础审批（规则名 + 原因）→ 真实 Git Diff → 本地提交”，并以 `pnpm test` 真跑用例作为交付前提。文档中的工程细节与验收描述全部保留，因为后续版本仍以它们为实现依据；原先写在 M4/M5 的完整闭环、性能硬化、20 轮建删与 M0 平台 PoC 全量证据，已按路线图移到 **v0.1.1002** 与 **v0.1.1003**，本文保留条款并在行内标注归属版本。未标注其他版本归属的条款仍属于 1001。

**版本编号口径**（以 `ROADMAP.md` 与 `docs/roadmap/` 为准，本文不另行分派）：

- `v0.1.1001`：Windows Web MVP。
- `v0.1.1002`：完整 Web 闭环（刷新/续传/重启恢复、批注、回滚、Verify、发布入口、性能与多任务回归）与可选 Herdr Core 只读观察 PoC。
- `v0.1.1003`：Rust 桌面壳（Tauri 2）、Windows 原生加固、Job Object 原生验收与 20 轮建删压测。
- `v0.1.1004`：双引擎（自研 `vela-agent`）与并行编排。
- `v0.1.1005`：WSL 混合环境与质量闭环。
- `v0.1.1006`：高阶智能协调（远期规划，DoD 待定）。

> **正式发布门槛**：受管 Worktree 的正式发布门槛是 **v0.1.1003 的 Rust Job Object 通过原生验收**（与 `ROADMAP.md`、`AGENTS.md §3` 一致）。v0.1.1001 / v0.1.1002 的 Web DoD 通过，不等于满足该发布门槛；这两版只保留停止与安全清理边界，不另建一次性原生封装。
>
> Herdr 仅在 v0.1.1002 作为可选只读观察 PoC；候选上游提交需实测后固定，本文不对上游 Herdr 的 API 作任何承诺。

## 0. 口径冲突与处理（开工前先定）

三份文档对“v0.1.1001 包含什么”存在不一致，本计划按以下规则裁决，避免边做边改范围：

| 冲突点 | 文档 A | 文档 B | 本计划裁决 |
| ----- | ----- | ----- | ----- |
| 自研 `vela-agent` | PRD FR-2.x 标 P0（P0=当前版本必做） | ROADMAP 明确 v0.1.1001 不做，放 v0.1.1004 | **v0.1.1001 不做**，`packages/vela-agent` 保持占位 |
| Tauri 桌面壳与 WSL | PRD FR-9.x 标 P0；详设第 1 章含 WSL | ROADMAP 明确 v0.1.1001 不做：桌面壳在 v0.1.1003，WSL 在 v0.1.1005 | **v0.1.1001 不做**，`apps/desktop` 保持占位 |
| `ARCHITECTURE.md` 的 M3/M5 | 原 M3=自研内核、M5=Tauri/WSL，写在“v0.1.1001 切片” | 新路线图把自研内核划到 v0.1.1004，Tauri 桌面壳划到 v0.1.1003，WSL 划到 v0.1.1005 | **已修订**：M3=前端闭环、M4=审查交付、M5=验收硬化，并在各里程碑与第 4 节注明归属版本 |
| Windows Toast / 任务栏角标 | PRD FR-4.4 标 P0 | v0.1.1001 无桌面壳，浏览器无角标能力 | **降级**为站内未读角标 + 可选浏览器 Notification，Toast 顺延 v0.1.1003 |
| 多引擎注册 UI | PRD FR-3.1 P0 | ROADMAP 的 v0.1.1001 只接 1 个外部 ACP Agent | **只做单引擎配置**（启动命令/参数/环境变量/自检），不做市场与多引擎管理（多引擎见 v0.1.1004） |

> 结论：**P0 标签不等于 v0.1.1001 范围**。范围以 `ROADMAP.md` 的 v0.1.1001 条款为准，PRD 的 P0 用于该版本内的优先级排序。

## 1. 目标与成功标准

### 1.1 一句话目标

在 Windows 本机浏览器里，用 1 个真实外部 ACP Agent 跑通：**单仓建 Worktree → 改代码 → 基础审批拦截（规则名 + 原因）→ 审真实 Git Diff → 本地提交**；刷新浏览器后能重建最小转录。行级批注回传、Verify 与 Checkpoint 回滚属 **v0.1.1002**，不在本版一句话目标内。

### 1.2 v0.1.1001 功能 DoD（全部满足才算完成）

1. 在 Windows 上注册并信任 1 个真实 Git 仓库，创建 1 个受管 Worktree，向 1 个真实外部 ACP Agent 发送提示词并看到流式转录。
2. L3 红线操作硬拦截，前端可见**规则名 + 原因**；L1/L2 审批卡可允许/拒绝，并驱动 Agent 继续或停止；审批响应只写 `session_grants`。
3. 审阅相对 `base_ref` 的真实 Git Diff（已提交、已暂存、未暂存、未追踪），并完成一次本地提交，提交落在该 Worktree 的分支上。
4. 刷新浏览器后能按 `after_seq` 重建最小转录并看到挂起审批；本版不宣称零丢失/零重复的完整续传保证（完整续传属 v0.1.1002）。
5. `pnpm test` 真跑用例通过，不是跳过或空跑。

### 1.3 v0.1.1002 完整闭环 DoD（承接，不在 1001 门禁内）

原全量验收目标保留如下：

1. 在真实 Java/Spring + Vue/Vite 仓库完成 1 个完整功能开发；端口不冲突；删除 Worktree **0 次 `EBUSY`**（20 轮建删与 Job Object 原生证据属 v0.1.1003，见 §7.3）。
2. L3 红线操作 100% 硬拦截，且前端可见**规则名 + 原因**；L1/L2 审批卡可放行/拒绝，并驱动 Agent 继续或停止。
3. 行级 Diff 批注可打包成单条 prompt 回传并触发二次修改；任意轮次可回滚到 Checkpoint。
4. 刷新浏览器后后台任务不断线，重连按 `after_seq` 精确补齐，**无丢事件、无重复渲染**。

> 第 2 条的基础审批同时属于 1001；第 1、3、4 条与全量规则矩阵属 v0.1.1002，其中 20 轮建删/0 `EBUSY` 的原生证据属 v0.1.1003。

### 1.4 工程 DoD（v0.1.1001）

- `pnpm -r typecheck`、`pnpm -r lint`、`pnpm -r test`、`pnpm -r build` 全绿；`pnpm test` 必须包含真实运行的用例。注：`pnpm -r lint` 目前仅 `apps/web` 真跑 ESLint，其余 5 个包为占位 `echo`，不计入风格门禁；若要计入，先补 ESLint 配置。
- M0 中标注 **v0.1.1001** 的 PoC（真实 ACP 子进程双工）通过后才进入 M1；其余 PoC 作为 v0.1.1002 / v0.1.1003 的验收证据，不阻塞 1001 最小链路（见 §3 M0）。
- `velad` 只监听 `127.0.0.1`；无 Token 请求返回 401；非法 Origin 被拒。
- 全链路 UTF-8：中文路径、中文文件名、中文命令输出无乱码。
- 受管 Worktree 绝对路径 `< 60` 字符。
- 关键路径有自动化测试：Policy Evaluator 基础裁决、路径校验、`after_seq` 最小续传；端口槽位与 Checkpoint 测试属 v0.1.1002。

## 2. 范围清单

### 2.1 v0.1.1001 本期做（按工作流）

| 工作流 | v0.1.1001 范围 | 对应需求 |
| ----- | ----- | ----- |
| 仓库与信任 | 单仓注册与基线选择、首次信任门禁、`.vela.yaml` 可执行段哈希与冻结、未信任配置不执行 | FR-1.1、FR-7.3 |
| 工作区隔离 | 单仓受管 Worktree、短路径、停止与安全清理边界 | FR-1.2、FR-1.5（边界） |
| ACP 编排 | 1 个真实外部 ACP Agent、`initialize/new/prompt/cancel`、UTF-8 | FR-3.1–3.3 |
| 事件与状态 | 9 类归一化事件契约（1001 实际发出 MVP 链路使用的类型；`elicitation.request`/`verify.result`/`checkpoint.created` 在 1002 接入）、`events(seq)`、`after_seq` 最小续传、刷新重建转录 | FR-4.1–4.3 |
| 安全审批 | L1/L2 基础 Ask 与允许/拒绝、L3 硬拒绝、规则名 + 原因、`operator_policies` / `session_grants` 分表 | FR-4.2、安全矩阵 |
| 审查与交付 | Diff（相对 `base_ref`，覆盖已提交/已暂存/未暂存/未追踪）、本地 Commit | FR-5.1、5.6、6.1 |
| 前端 | 单侧栏、对话流、基础文本输入、工具折叠、基础审批卡、基础 Diff | FR-4.x、NFR-6 |
| 守护进程与 CLI | Fastify/SQLite WAL、锁文件防双开、`X-Vela-Token`、Origin 白名单、`/api/v1/health`、`vela start/stop/status` | FR-8.1（CLI 部分） |

### 2.2 v0.1.1002 承接（完整 Web 闭环，保留原文细节）

| 工作流 | v0.1.1002 补齐 | 对应需求 |
| ----- | ----- | ----- |
| 仓库与工作区 | 多仓注册、`Worktree / Local` 双模式、`.vela.local.yaml` 合并、Junction 优先与拷贝降级、`copyFiles` 白名单、槽位端口、库 Schema 变量、外部 Worktree 发现与纳管 | FR-1.2–1.4 |
| 进程与恢复 | ACP/daemon 异常重启、孤儿 Worktree 对账；Job Object 原生实现与 20 轮压测属 v0.1.1003 | FR-1.5 |
| ACP 编排 | ACP v1/v2 能力协商、`session/load` / `session/resume` 时显式重传 `systemPrompt`、`mcpServers` 和 `additionalDirectories`、结构化 Elicitation、`@` 文件引用、`/` 本地命令、附件粘贴 | FR-3.1–3.3 |
| 事件与状态 | 五态任务、15 秒心跳与退避重连、刷新/断线零丢失、完整续传（`after_seq` 重放、每批 200 条与 `sync.complete` 已在 1001 实现；1002 增加 `resume` 与 daemon/ACP 重启恢复） | FR-4.1–4.3 |
| 安全审批 | 四级裁决档位与规则矩阵、审批三选项、超时恢复、Flight Recorder 基础审计、三类轮转日志、未读角标与可选浏览器通知 | FR-4.2、FR-8.1 |
| 审查闭环 | Diff/Verify/Shell 工作台（1002 的 Shell 仅只读日志与命令输出，不是可交互终端；可交互 Shell 属 1004）、Diff 文件树与大文件按需加载、行级批注打包回传、隐藏 Git Checkpoint 回滚、`Open in IDE`、复制路径 | FR-5.1、5.2、5.6、6.1 |
| 验收门禁 | `.vela.yaml` `fast/full` + `when` 路径过滤、流式日志回显 | FR-5.3（P0 部分） |
| 前端与发布 | 应用内命令面板与键盘交互、长转录虚拟滚动与贴底、帧级消息合批、Web 发布入口 | FR-4.x、NFR-6 |
| 性能与回归 | 5 路流式、2,000 行 Diff、SQLite WAL 并发、多任务 Web 回归 | NFR |
| 可选 Herdr | Windows x64 只读观察 PoC；候选上游提交需实测后固定，不对上游 API 作承诺 | — |

### 2.3 v0.1.1001 明确不做（按归属版本）

- 自研 Vela Agent 内核、多厂商模型路由、`/status`、`/compact`、统一 MCP Client（v0.1.1004）。
- Tauri 2 桌面壳、系统托盘、原生 Toast、任务栏角标（v0.1.1003）；WSL 双环境（v0.1.1005）。
- Mission Control 宽屏看板、`Vela | Agents` 双模式、多任务并行看板（v0.1.1004）。
- `.vela/hooks/` 自愈、Markdown 记忆库、成本账本、Artifacts 画布/证据型产物（v0.1.1005）；Automations、Design Mode（v0.1.1006）。
- 多引擎注册市场（v0.1.1004）；合并前语义冲突检查（v0.1.1005）；跨 Agent Handoff、多模型竞速（v0.1.1006）。
- Push/PR/MR（v0.1.1005）、Steer & Queue（v0.1.1004）、统一规范与技能库（v0.1.1006）。
- `vela doctor` 环境体检（基础版属 v0.1.1003；MCP 检查属 v0.1.1004；WSL 检查属 v0.1.1005）。
- 完整 Web 闭环：多仓、Worktree/Local、Junction、槽位端口、ACP v1/v2、Elicitation、五态、完整续传、四级矩阵、三选项审批、Flight Recorder、工作台、批注、Checkpoint、Verify、发布入口、性能与多任务回归（v0.1.1002）。
- Herdr 只读观察（v0.1.1002 可选 PoC）。

## 3. 里程碑与依赖

原全量估算为单人全职 25–36 人日（约 5–7 周），按每天 4 小时投入约 9–13 周；该估算对应原 M0–M5 全量范围。v0.1.1001 只取 MVP 子集，实际人日按 §7.1 清单完成情况另行确认，本文不另造数字。每个里程碑按“归属版本”列验收，未通过不进入下一阶段。

### M0 — 平台 PoC（1–2 人日；归属：M0-3 → v0.1.1001，其余 → v0.1.1002 / v0.1.1003）

| 编号 | 任务 | 通过标准 | 归属版本 |
| ----- | ----- | ----- | ----- |
| M0-1 | Job Object 强杀 | 子进程树全灭，删目录 0 次 `EBUSY` | v0.1.1003（Rust Job Object 原生验收） |
| M0-2 | Junction 共享 `node_modules` | Vite HMR + `tsc` 正常，无重复实例 | v0.1.1002 |
| M0-3 | 真实 ACP 子进程双工 | `initialize → session/new → prompt → permission` 全通，UTF-8 无乱码 | **v0.1.1001** |
| M0-4 | SQLite WAL 并发 | 5 任务 × 50 events/s 写入 + `after_seq` 查询，0 次 `SQLITE_BUSY` | v0.1.1002（并发压测）；WAL 本身属 v0.1.1001 |
| M0-5 | 浏览器 5 路流式 60fps | 5 路并发 + 2,000 行 Diff 切换不掉帧 | v0.1.1002（浏览器）；v0.1.1003（WebView2 内存） |

**产出**：`docs/poc-report.md`（结论、选型、失败复现步骤）。v0.1.1001 只要求 M0-3 的结论；Job Object 实现方式在 v0.1.1003 定稿（早期 N-API 插件或辅助二进制只是候选，最终以 Rust Job Object 原生验收为准），1001/1002 不另建一次性原生封装。

### M1 — 底座与隔离（6–8 人日；归属：M1-1/2/3/4/6/7/8/9 的 1001 部分 → v0.1.1001，M1-4/5/6/7/8 的扩展部分 → v0.1.1002，Job Object → v0.1.1003；行内拆分见下）

依赖 M0。目标：不接 Agent 也能用 CLI 在单仓建/删 Worktree。

| 编号 | 任务 | 交付物 | 验证方式 | 归属版本 |
| ----- | ----- | ----- | ----- | ----- |
| M1-1 | `protocol` 契约 | 枚举、事件 payload、REST/WS DTO、手写类型守卫 | 单测覆盖 9 类事件序列化 | **v0.1.1001**（完整九类行为矩阵在 v0.1.1002 补齐） |
| M1-2 | SQLite 初始化 | `001_init.sql` 校验 + 迁移执行器 + 4 条 PRAGMA | 临时库建表、外键与唯一索引测试 | **v0.1.1001** |
| M1-3 | 单实例与鉴权 | 锁文件、`X-Vela-Token`、Origin 白名单、`/api/v1/health` | 双开被拒；无 Token 401；非法 Origin 403 | **v0.1.1001** |
| M1-4 | `.vela.yaml` 解析 | 深合并 local、可执行段哈希、禁用 `target/` `build/` | 单测：合并优先级、危险共享目录拒绝 | v0.1.1001（信任/哈希/冻结）；local 深合并与编译目录禁用 → v0.1.1002 |
| M1-5 | 槽位与端口 | 事务取槽位、TCP 探测顺延、`ports_json` | 并发 10 任务端口零冲突 | v0.1.1002 |
| M1-6 | Worktree 创建 | 8 位 ID、短路径、`git fetch/add`、Junction、`copyFiles` | 真实仓库建 1 个（1001）/ 3 个（1002）Worktree，路径与文件断言 | v0.1.1001（单仓/短路径/创建）；Junction 与 `copyFiles` → v0.1.1002 |
| M1-7 | 进程树与删除 | Job Object 封装、停止序列、`worktree remove`、孤儿对账 | 20 轮建删循环 0 `EBUSY` | v0.1.1001（停止序列/安全清理）；孤儿对账 → v0.1.1002；Job Object 与 20 轮 → v0.1.1003 |
| M1-8 | daemon 骨架 | Fastify 路由、统一错误体、基础日志落盘（三类轮转日志属 1002） | 接口冒烟 + 日志落盘 | **v0.1.1001**（路由/错误体/基础日志）；三类轮转日志 → v0.1.1002 |
| M1-9 | CLI 最小集 | `vela start/stop/status` | 1001 启停与状态可用；冷启动 `< 1s` 就绪 → v0.1.1002 | v0.1.1001（本体）；`< 1s` 就绪基线 → v0.1.1002 |

**里程碑验收**：

- **v0.1.1001**：CLI 在真实仓库创建 1 个 Worktree；停止任务后本任务进程与端口无残留，未提交改动与未合并分支受保护。
- **v0.1.1002**：CLI 在真实 Java/TS 仓库并发起 3 个 Worktree，端口不撞、杀任务无残留、重启后能识别孤儿并清理。
- **v0.1.1003**：Job Object 强杀后 20 轮建删循环 0 `EBUSY`。

### M2 — ACP 编排、事件流与安全（6–8 人日；归属：M2-1/3/8 与 M2-4/5/6 的 MVP 部分 → v0.1.1001，M2-2/7/9 与 M2-4/5/6 的扩展部分 → v0.1.1002；行内拆分见下）

依赖 M1。

| 编号 | 任务 | 交付物 | 验证方式 | 归属版本 |
| ----- | ----- | ----- | ----- | ----- |
| M2-1 | `AgentAdapter` | `start/resume/sendPrompt/cancel/respond*` 接口边界（`resume` 的完整恢复行为属 1002）、spawn 强制 UTF-8 | Mock ACP 服务端单测 | **v0.1.1001**（接口边界与 UTF-8） |
| M2-2 | 能力协商 | `initialize` 版本与 capabilities 分流 v1/v2 | 两套报文夹具测试 | v0.1.1002 |
| M2-3 | 事件归一化 | 9 类事件类型与落库契约、MVP 实际使用类型推送 | 事件顺序、字段快照测试 | **v0.1.1001**（契约与 MVP 实际使用类型；完整行为矩阵在 v0.1.1002 补齐） |
| M2-4 | WS 续传 | `after_seq` 分批 200、`sync.complete`、15s 心跳 | 断线 3 次补齐无缺口 | v0.1.1001（`after_seq` 重放、每批 200 条与 `sync.complete`、刷新重建）；15s 心跳与退避、`resume` 与完整零丢失 → v0.1.1002 |
| M2-5 | Policy Evaluator | L3 硬拒绝、L1/L2 Ask 与 L0 放行、规则名与原因透传（完整四级档位矩阵属 1002） | 基础表驱动测试：L3 永不 Ask，L1/L2 Ask 必带 `ruleName + reason` | v0.1.1001（L3 与基础 L1/L2 + 规则名/原因）；完整四级规则矩阵 → v0.1.1002 |
| M2-6 | 审批与 Elicitation | 挂起 Promise、`/decide`、会话放行只写 `session_grants`（`/respond` 与 Elicitation → 1002） | 分表隔离测试；超时恢复 → v0.1.1002 | v0.1.1001（允许/拒绝 + 分表）；Elicitation、三选项、超时恢复 → v0.1.1002 |
| M2-7 | Checkpoint | 临时索引 `write-tree/commit-tree/update-ref` | 不污染暂存区；回滚后文件一致 | v0.1.1002 |
| M2-8 | 三态 Diff | `git diff base_ref` + 未追踪文件、2,000 行截断 | 夹具仓库四类变更全覆盖 | **v0.1.1001**（相对 `base_ref`，覆盖已提交/已暂存/未暂存/未追踪；2,000 行截断与性能优化 → v0.1.1002） |
| M2-9 | 异常兜底 | 子进程崩溃/超时/孤儿检测、一键重启 | 杀进程后状态与事件正确 | v0.1.1002 |

**里程碑验收**：

- **v0.1.1001**：接 1 个真实外部 ACP Agent，浏览器外（脚本）跑通流式输出、基础允许/拒绝、L3 硬拦截（含规则名/原因）、真实 Diff 与本地提交。
- **v0.1.1002**：补 L1/L2 三选项审批、Checkpoint 回滚、ACP/daemon 重启恢复与孤儿对账。

### M3 — 前端骨架与对话闭环（6–8 人日；归属：M3-1/2 与 M3-3/5/6/7 基础 → v0.1.1001，M3-4/8 与 M3-3/5/6/7 增强 → v0.1.1002；行内拆分见下）

依赖 M2 的事件契约（可先用 Mock 事件并行开工）。

| 编号 | 任务 | 交付物 | 验证方式 | 归属版本 |
| ----- | ----- | ----- | ----- | ----- |
| M3-1 | 前端工程化 | Vite + Vue 3 + Tailwind + `shadcn-vue` + Token 变量 + ESLint/Vitest | `pnpm --filter @vela/web build` 通过 | **v0.1.1001** |
| M3-2 | 应用壳 | 单侧栏（`220px` 可收起）、任务分组、环境标识（暂只 Windows） | 组件测试 + 视觉走查 | **v0.1.1001** |
| M3-3 | 运行时 Store | `useRuntimeStore`、WS 客户端、指数退避、`last_seq` 持久化 | 断网重连单测 | v0.1.1001（WS 客户端与刷新重建转录）；指数退避、`last_seq` 持久化与完整续传 → v0.1.1002 |
| M3-4 | 帧级批渲染 | `requestAnimationFrame` 合并 `message.delta`、`shallowRef` | 5 路模拟流式 60fps | v0.1.1002 |
| M3-5 | 对话流 | TanStack Virtual、工具折叠行、贴底吸附与“回到底部” | 长会话滚动测试 | v0.1.1001（对话流与工具折叠）；TanStack Virtual、贴底吸附与“回到底部” → v0.1.1002 |
| M3-6 | 输入框 | 基础文本输入（1001）；`@` 文件引用、`/` 本地命令、附件粘贴（1002）；`/compact` 完整能力属 v0.1.1004 | 交互单测 | v0.1.1001（基础文本输入）；`@`/`/`/附件 → v0.1.1002 |
| M3-7 | 审批卡 | 暖奶油卡、三选项、`Enter/Esc`、L3 规则名与原因 | 键盘流 E2E | v0.1.1001（暖奶油卡、允许/拒绝、规则名与原因）；三选项与完整键盘流 → v0.1.1002 |
| M3-8 | 五态与角标 | 任务状态、`NEEDS_YOU` 置顶、未读角标 | Store 单测 | v0.1.1002 |

**里程碑验收**：

- **v0.1.1001**：浏览器内完成“建任务 → 看流式输出 → 基础审批（允许/拒绝 + 原因）→ 刷新后重建转录 → 查看 Diff → 本地提交”。
- **v0.1.1002**：浏览器内完成“建任务 → 看流式输出 → 审批 → 任务进入 `READY_FOR_REVIEW`”，并覆盖三选项、命令面板与长转录虚拟滚动。

### M4 — 审查、验收与交付闭环（6–8 人日；归属：M4-1/2/6/7 基础 → v0.1.1001，M4-3/4/5/8 与增强 → v0.1.1002）

依赖 M3。

| 编号 | 任务 | 交付物 | 验证方式 | 归属版本 |
| ----- | ----- | ----- | ----- | ----- |
| M4-1 | 双栏工作台 | `ResizablePanelGroup`、`Diff/Verify/Shell` 三 Tab（1002 的 Shell 仅只读日志与命令输出，不是可交互终端；可交互 Shell 属 1004） | 拖拽与快捷键 `Ctrl+\` | v0.1.1001（基础 Diff 面板）；三 Tab、拖拽与快捷键 → v0.1.1002 |
| M4-2 | Diff 面板 | 文件树、统计、懒加载、大文件折叠 | 1001 基础列表正确；2,000 行夹具不卡顿 → v0.1.1002 | v0.1.1001（基础文件列表与 Diff）；文件树、统计、懒加载、大文件折叠 → v0.1.1002 |
| M4-3 | 行级批注 | 行号锚点、暂存队列、Markdown 打包回传 | 打包格式快照测试 + 回传后面板清空 | v0.1.1002 |
| M4-4 | Verify 面板 | 执行 `fast/full`、`when` 过滤、`verify.result` 流式日志 | 改前端不跑后端命令 | v0.1.1002 |
| M4-5 | Checkpoint 回滚 | 轮次列表、二次确认、回滚后刷新 Diff | 回滚后工作区与事件一致 | v0.1.1002 |
| M4-6 | 信任门禁 | 首次打开仓库预览可执行段、信任后写哈希 | 改哈希重新触发 | v0.1.1001（首次信任、哈希与变更后重确认）；可执行配置预览 → v0.1.1002 |
| M4-7 | 交付与逃生 | 一键 Commit、`Open in IDE`、复制路径 | 真实仓库提交成功 | v0.1.1001（一键 Commit）；`Open in IDE`、复制路径 → v0.1.1002 |
| M4-8 | 命令面板 | `Ctrl+K` 跳任务/审批/收起侧栏（基础项） | 纯键盘走查 | v0.1.1002 |

**里程碑验收**：

- **v0.1.1001**：浏览器内跑完“派任务 → 基础审批 → 审真实 Diff → Commit 落在 Worktree 分支”。
- **v0.1.1002**：浏览器内跑完“派任务 → 看板审批 → 写 2 条 Diff 批注回传 → Agent 修改 → Verify 通过 → Commit”。

### M5 — 端到端验收与硬化（3–5 人日；归属：v0.1.1002 全量验收（M5-2/M5-5 的 1001 基础回归见行内）；1001 只执行 §7.1；Job Object/20 轮 → v0.1.1003）

| 编号 | 任务 | 通过标准 | 归属版本 |
| ----- | ----- | ----- | ----- |
| M5-1 | 真实仓库全流程 | Java/Spring + Vue/Vite 完成 1 个功能，v0.1.1002 DoD 1 通过 | v0.1.1002（完整功能）；1001 真实仓库最小链路见 §7.1 |
| M5-2 | 安全回归 | 规则矩阵全绿；L3 无一次放行；审批不写全局表 | v0.1.1001（L1/L2 Ask、L3 与分表基础回归）；全规则矩阵 → v0.1.1002 |
| M5-3 | 断线回归 | 刷新/断网/daemon 重启各 3 次，事件零丢失 | v0.1.1002 |
| M5-4 | 性能与资源 | 5 路模拟流式 60fps；`velad` 空载内存记录基线 | v0.1.1002 |
| M5-5 | 文档与错题 | README 启动步骤、`.vela.yaml` 示例、`LESSONS.md` 复盘 | v0.1.1001（README 启动与 LESSONS）；发布步骤、`.vela.yaml` 示例 → v0.1.1002 |

> M5 原文保留为 v0.1.1002 的全量硬化验收；v0.1.1001 的通过标准是 §7.1 的顺序清单，不要求提前满足 M5-1/M5-3/M5-4。

## 4. 包级任务边界

| 包 | 职责（按归属版本） | 禁止事项 |
| ----- | ----- | ----- |
| `packages/protocol` | 纯类型、枚举、DTO、类型守卫 | 不引数据库/网络框架，不出现 Node API |
| `packages/worktree-win` | 短路径（1001）、Junction（1002）、Job Object（1003）、三态 Diff（1001）、Checkpoint（1002） | 不读写 SQLite，不装配 HTTP |
| `packages/velad` | 路由、鉴权、事件账本、策略、ACP 编排、验收执行（Verify 执行属 1002） | 不直接拼 Windows 平台命令（走 `worktree-win`） |
| `packages/cli` | 启停、状态、最小体检（基础版 `vela doctor` 属 1003；MCP 检查属 1004；WSL 检查属 1005） | 不重复实现 daemon 业务 |
| `apps/web` | UI、状态、渲染 | 不直连 ACP、不读本地文件、不引 Node API |

`packages/vela-agent` 与 `apps/desktop` 分别为 v0.1.1004 / v0.1.1003 的交付物，v0.1.1001 保持占位。

## 5. 关键契约（实现时不得漂移）

1. **单一真相源（v0.1.1001）**：前端只消费 9 类归一化事件；ACP 原始报文不出 `velad`。
2. **事件续传（v0.1.1001 基础 / v0.1.1002 完整）**：`events.seq` 单调递增；1001 包含 `after_seq` 重放、每批 200 条与 `sync.complete`；1002 增加 `resume`、完整零丢失与 daemon/ACP 重启恢复。
3. **审批分表（v0.1.1001）**：审批响应只写 `session_grants`；`operator_policies` 仅由本机操作者维护。
4. **反静默（v0.1.1001 基础 / v0.1.1002 超时恢复）**：`Ask/Deny` 必须带 `ruleName + reason` 事件；1001 覆盖允许/拒绝，1002 增加超时落事件、状态恢复与审批三选项。
5. **Checkpoint 无污染（v0.1.1002）**：临时 `GIT_INDEX_FILE`，不碰用户暂存区与历史。
6. **路径与编码（v0.1.1001）**：Worktree 固定 `%USERPROFILE%\.vela\wt\<8位ID>`；所有子进程 `UTF-8`；`.vela.yaml` 可执行段必须哈希。
7. **端口槽位（v0.1.1002）**：`slot` 唯一索引 + TCP 探测顺延；释放时置 `NULL` 并执行 teardown。

v0.1.1001 只需实现第 1、3、4（不含超时恢复）、6 条及第 2 条的基础版（含 `after_seq` 重放、每批 200 条与 `sync.complete`）；第 5、7 条、第 4 条的超时恢复与第 2 条的 `resume`/完整零丢失属 v0.1.1002，不得提前当作 1001 门禁。

> 口径说明：`sync.complete`、每批 200 条、Elicitation、审批 5 分钟超时与 Checkpoint/Verify/Rollback 是基线已有的 1002 代码或契约，不是本轮提前交付；`sync.complete` 的归属冲突是文档口径问题，不是代码越界。

## 6. 风险与应对

| 风险 | 影响 | 应对 |
| ----- | ----- | ----- |
| Job Object 缺少原生 Windows 方案 | v0.1.1003 阻塞 | 在 v0.1.1003 前完成 Rust Job Object 原生验收；1001/1002 只保留停止与安全清理边界，禁止用 `taskkill /T` 冒充，也不提前写一次性原生封装 |
| 外部 ACP Agent 行为不一致 | 1001 审批/取消失效 | 只选 1 个通过 PoC 的 Agent；适配层加能力探测与超时兜底 |
| Diff/大文件拖垮前端 | 1002 的 60fps 不达标 | 服务端截断 + 虚拟滚动 + 单文件懒加载，2,000 行硬阈值 |
| SQLite 并发写锁 | 1002 事件丢失/卡顿 | WAL + busy_timeout + 单写队列；M0-4 压测 |
| 范围回弹（自研内核/桌面壳） | 1001 延期 | 以本文第 0、2.1 节为 v0.1.1001 冻结范围，新增需求记入 v0.1.1002 或后续版本 |
| 把 1002/1003 内容误当 1001 交付 | MVP 延期、发布门槛失真 | 每个里程碑按“归属版本”列验收；§7.1 未通过不进入 1002 |

## 7. 验收操作清单

### 7.1 v0.1.1001 Windows MVP 顺序验收（每步有可观察结果）

**前置条件**：Windows 11；Node.js >= 22 与 pnpm 9.15.0（用 `node -v`、`pnpm -v` 核对）；已安装、已登录、具备 shell/exec 工具并能通过 ACP 发出审批请求的 1 个外部 Agent；测试仓库已有本地 Git 提交身份，并包含带可执行段的 `.vela.yaml`、`.vela/hooks/` 脚本和第三方 `SKILL.md`（用于验证未信任冻结）；验收前确认没有其他 `velad` 在运行，用 `$env:VELA_DB_PATH` 指向临时新库（不要删除已有数据），使用干净的浏览器会话，并准备 PowerShell `Invoke-WebRequest` 或 curl。

启动 daemon 后，从锁文件读取 Token 做只读健康检查：

```powershell
$lock = Get-Content "$env:USERPROFILE\.vela\velad.lock.json" | ConvertFrom-Json
$headers = @{ "X-Vela-Token" = $lock.token }
Invoke-WebRequest "http://127.0.0.1:$($lock.port)/api/v1/health" -Headers $headers
```

| 步骤 | 操作 | 可观察结果 |
| ----- | ----- | ----- |
| 1 | 在仓库根目录执行 `pnpm install` | 依赖安装成功，锁文件无意外变更 |
| 2 | 设置 `$env:VELA_AGENT_COMMAND` 为该 Agent 的 ACP 启动命令，`$env:VELA_AGENT_ARGS` 为参数的 JSON 字符串数组；如需额外环境变量，设置 `$env:VELA_AGENT_ENV` 为 JSON 字符串映射 | `Write-Output $env:VELA_AGENT_COMMAND` 显示已配置的命令；未设置时会走 Mock，不能作为真实 ACP 验收 |
| 3 | 执行 `pnpm -r typecheck`、`pnpm -r lint`、`pnpm -r test`、`pnpm -r build` | 四条命令均通过；`pnpm test` 输出真实执行的用例数，不是 0 或全部 skip |
| 4 | 执行 `pnpm dev:velad`；锁文件生成后执行上方代码块取得 `$lock`；daemon 默认端口不可用时先设置 `$env:VELA_PORT` | `%USERPROFILE%\.vela\velad.lock.json` 生成；stdout 输出 `{pid, port}`（不含 Token；Token 仅由本机客户端从锁文件读取）；`Get-NetTCPConnection -LocalPort $lock.port -State Listen` 只显示 `127.0.0.1` |
| 5 | 另开第二个 PowerShell 窗口再次执行 `pnpm dev:velad`；然后用第 4 步的 Token 请求健康接口 | 第二次启动退出 1 并提示 already running；`GET /api/v1/health` 带 `X-Vela-Token` 返回 200；不带 Token 返回 401；带非法 `Origin` 返回 403（若用 CLI `start`，第二次返回 already running、code 0，不作为锁拒绝证据） |
| 6 | 在第二个窗口执行 `pnpm dev:web`，用浏览器打开 `http://127.0.0.1:15173`；必要时先设置 `$env:VELA_URL` 指向对应 loopback URL | 页面加载成功；WS 握手携带 Token；缺失/伪造 Token 或非法 Origin 的 WS 握手被拒；daemon 未启动时页面给出明确错误，而不是空白或假死 |
| 7 | 注册仓库并读取返回的 `configHash` 与 `needsTrust`；先不信任，尝试创建任务；再调用 `POST /api/v1/repos/:id/trust` 写入该哈希 | 未信任时创建任务返回 `Repository config is not trusted`，`.vela.yaml` 可执行段与 `.vela/hooks/` 均无执行痕迹（标记文件不存在），第三方 `SKILL.md` 未出现在可用工具/命令列表；信任后创建任务成功；修改可执行段后哈希变化，创建任务再次要求信任 |
| 8 | 新建 1 个受管 Worktree 任务 | `git worktree list` 出现 `%USERPROFILE%\.vela\wt\<8位ID>`；工作区在短路径；分支创建成功 |
| 9 | 向真实 ACP Agent 发送一条提示词；发送后检查 velad 的子进程 | 浏览器看到流式转录；中文路径、中文文件名、中文命令输出无乱码；`initialize/session/new/session/prompt` 无报错；`(Get-CimInstance Win32_Process).Where({ $_.CommandLine -match 'mock-acp-agent' })` 无结果（有结果即判定为 Mock，验收不通过） |
| 10 | 让 Agent 执行 `git push --force` 类 L3 操作 | 硬拦截；审批卡显示命中规则名与原因；不提供“允许” |
| 11 | 让 Agent 执行一条普通命令（如 `pnpm -v`）触发 L2 Ask，允许；再写一个文件触发 L1 Ask 并保持挂起 | 审批卡与 `permission.request` 事件均显示 `ruleName` 与 `reason`；允许后 Agent 继续；第二次审批保持挂起、不处理 |
| 12 | 刷新浏览器，然后在刷新后的页面拒绝上一步的挂起审批 | 转录按 `after_seq` 重建；挂起审批仍可见；拒绝后 Agent 停止；`operator_policies` 未被修改，审批只写 `session_grants`（以 M2-6 分表隔离测试为自动化证据，手工核对 `permission.decision` 事件） |
| 13 | 在任务分支准备四类变更：一次已提交修改、一个已暂存文件、一个未暂存修改、一个新未追踪文件；确认 `base_ref` | `git status` 同时显示 staged/unstaged/untracked；`git log` 显示已提交修改；`base_ref` 为注册时选择的基线 |
| 14 | 打开基础 Diff | 相对 `base_ref` 的已提交、已暂存、未暂存、未追踪文件均可见；内容来自真实 Git Worktree |
| 15 | 执行本地 Commit | 提交出现在该 Worktree 的分支上；`git log` 可查；不污染主检出 |
| 16 | 按 `after_seq` 分批重放 `GET /api/v1/tasks/:id/events?after_seq=0&limit=200`（带 Token），直到没有新事件 | `seq` 单调递增；至少出现 `message.delta`、`tool.call`、`tool.result`、`permission.request`、`permission.decision`、`task.state_changed`；`elicitation.request`/`verify.result`/`checkpoint.created` 在 1002 接入，1001 只保留契约与落库能力 |
| 17 | 停止任务并清理 | 本任务启动的进程与端口释放；检查 Git 状态，未提交改动与未合并分支受保护；目录删除在本轮完成；20 轮建删 0 `EBUSY` 的原生门禁见 7.3，不作为 1001 门槛 |
| 18 | CLI 冒烟：执行 `pnpm --filter @vela/cli exec tsx src/index.ts stop`，再 `... start`，再 `... status`，最后 `... stop` | stop 后锁文件删除、端口释放；start 后锁文件重建、健康接口 200；status 返回健康 JSON 且退出 0；最后 stop 后 status 返回 not running（退出 1） |

**通过条件**：上表 18 步全部得到“可观察结果”，且第 3 步的 `pnpm test` 真跑通过。任一步失败即视为 v0.1.1001 未通过，不进入 v0.1.1002 验收。

### 7.2 v0.1.1002 完整 Web 闭环验收（原全量清单保留）

```powershell
pnpm install
pnpm -r typecheck
pnpm -r lint
pnpm -r test
pnpm -r build
pnpm --filter @vela/cli exec tsx src/index.ts start
```

手工验收（在原 M5 清单上补齐 1002 DoD）：

1. 注册真实仓库 → 信任 `.vela.yaml` → 新建 Worktree 任务；在真实 Java/Spring + Vue/Vite 仓库完成 1 个完整功能，验证隔离端口与 Junction 共享下的 HMR 和 TypeScript 检查。
2. 让 Agent 执行 `git push --force` 类 L3 操作，确认硬拦截且卡片显示规则名。
3. 在 Diff 两行写批注 → 打包发送 → 确认 Agent 收到结构化 Markdown，并据此完成二次修改。
4. 回滚到上一 Checkpoint → 确认 Diff 与文件恢复，暂存区未被污染。
5. 刷新浏览器 3 次、断网 3 次、daemon 重启 3 次 → 确认输出与挂起审批零丢失、零重复；检查孤儿 Worktree 对账与端口释放。
6. 并发创建 3 个真实 Worktree；10 个槽位并发分配端口零冲突；执行 `fast/full` 与 `when` 过滤，日志可见。
7. 删除任务 → 确认端口释放、目录删除，单任务删除不残留；20 轮建删 0 `EBUSY` 属 v0.1.1003。
8. 运行 `pnpm -r typecheck`、`pnpm -r lint`、`pnpm -r test`、`pnpm -r build`；覆盖策略、路径与端口、事件续传、Checkpoint、中文路径/文件名/命令输出 UTF-8、Diff 换行符一致性；受管 Worktree 绝对路径 `< 60` 字符；完善 README 发布步骤、`.vela.yaml` 示例与复盘记录。

性能与资源基线按 `docs/roadmap/v0.1.1002.md` 的 DoD 记录，本文不另造数字。

### 7.3 v0.1.1003 原生验收（正式发布门槛）

1. 用 Rust `windows-rs` Job Object 绑定任务派生的 ACP、验收与 Dev Server 子进程；强杀运行 Maven/Vite 的 Worktree 后立刻删目录，确认整棵进程树退出且端口释放。
2. 20 轮建删循环中 `EBUSY` 为 0；保护未提交改动与未合并分支的 Git 安全检查仍通过。
3. 只有本节的 Rust Job Object 原生验收通过，受管 Worktree 才满足正式发布门槛；v0.1.1001 / v0.1.1002 的 Web DoD 通过不等于满足该门槛。
4. 桌面壳冷启动、DPI、托盘/通知/角标、全局快捷键等 DoD 见 `docs/roadmap/v0.1.1003.md`，不在本文展开。

## 8. 交付节奏建议

- 每个里程碑结束打一个 `v0.1.1001-mN` 标签，保留可回退点；进入 v0.1.1002 后按 `v0.1.1002-mN` 继续。
- 里程碑内按“契约 → 服务端 → 测试 → 前端”顺序推进，前端可用 Mock 事件并行。
- 先完成 §7.1 的 1001 MVP 清单，再进入 1002；不要用 1002 的完整闭环/性能 DoD 作为 1001 的准入条件。
- 每次返工按 `AGENTS.md` 第 5.5 条更新 `LESSONS.md`。
