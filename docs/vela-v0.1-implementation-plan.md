# Vela 第一期（V0.1）详细实施计划

**文档定位**：把 `docs/vela-v0.1-prd.md`、`docs/vela-v0.1-detailed-design.md` 收敛为可执行、可验收的单人开发计划。

**口径**：第一期 = **V0.1 最小可用闭环**（版本号 `0.1.xxxx`），形态为 **Windows 本地 `velad` + 浏览器 Web 版**，仅接入 **1 个外部 ACP Agent**。

**上游基线**：`ROADMAP.md`（版本切分）、`docs/ARCHITECTURE.md`（包边界）、`DESIGN.md`（前端契约）、`AGENTS.md`（工程红线）。

## 0. 口径冲突与处理（开工前先定）

三份文档对“V0.1 包含什么”存在不一致，本计划按以下规则裁决，避免边做边改范围：

| 冲突点 | 文档 A | 文档 B | 本计划裁决 |
| ----- | ----- | ----- | ----- |
| 自研 `vela-agent` | PRD FR-2.x 标 P0（P0=V0.1 必做） | ROADMAP 明确 V0.1 不做，放 V0.2 | **不做**，`packages/vela-agent` 保持占位 |
| Tauri 桌面壳与 WSL | PRD FR-9.x 标 P0；详设第 1 章含 WSL | ROADMAP V0.1 明确不做 | **不做**，`apps/desktop` 保持占位 |
| `ARCHITECTURE.md` 的 M3/M5 | 原 M3=自研内核、M5=Tauri/WSL，写在“V0.1 切片” | ROADMAP 把它们划到 V0.2/V0.3 | **已修订**：M3=前端闭环、M4=审查交付、M5=验收硬化，并在第 4 节注明 V0.2/V0.3 归属 |
| Windows Toast / 任务栏角标 | PRD FR-4.4 标 P0 | V0.1 无桌面壳，浏览器无角标能力 | **降级**为站内未读角标 + 可选浏览器 Notification，Toast 顺延 V0.3 |
| 多引擎注册 UI | PRD FR-3.1 P0 | ROADMAP V0.1 只接 1 个外部 ACP Agent | **只做单引擎配置**（启动命令/参数/环境变量/自检），不做市场与多引擎管理 |

> 结论：**P0 标签不等于 V0.1 范围**。范围以 `ROADMAP.md` 的 V0.1 In Scope 为准，PRD 的 P0 用于该版本内的优先级排序。

## 1. 目标与成功标准

### 1.1 一句话目标

在 Windows 本机浏览器里，用 1 个外部 ACP Agent 跑通：**建 Worktree → 改代码 → 审批拦截 → 审 Diff 写批注回传 → 验证 → 一键回滚**。

### 1.2 功能 DoD（全部满足才算完成）

1. 在真实 Java/Spring + Vue/Vite 仓库完成 1 个完整功能开发；端口不冲突；删除 Worktree **0 次 `EBUSY`**。
2. L3 红线操作 100% 硬拦截，且前端可见**规则名 + 原因**；L1/L2 审批卡可放行/拒绝，并驱动 Agent 继续或停止。
3. 行级 Diff 批注可打包成单条 prompt 回传并触发二次修改；任意轮次可回滚到 Checkpoint。
4. 刷新浏览器后后台任务不断线，重连按 `after_seq` 精确补齐，**无丢事件、无重复渲染**。

### 1.3 工程 DoD

- `pnpm -r typecheck`、`pnpm -r lint`、`pnpm -r test`、`pnpm -r build` 全绿。
- 5 个 PoC（详设第 8 章）全部通过后才进入 M1。
- `velad` 只监听 `127.0.0.1`；无 Token 请求返回 401；非法 Origin 被拒。
- 全链路 UTF-8：中文路径、中文文件名、中文命令输出无乱码。
- 受管 Worktree 绝对路径 `< 60` 字符。
- 关键路径有自动化测试：Policy Evaluator、端口槽位、路径校验、Checkpoint、`after_seq` 续传。

## 2. 范围清单

### 2.1 本期做（按工作流）

| 工作流 | 本期范围 | 对应需求 |
| ----- | ----- | ----- |
| 仓库与信任 | 多仓库注册、默认基线、`.vela.yaml` + `.vela.local.yaml` 解析、首次信任门禁 | FR-1.1、FR-7.3 |
| 工作区隔离 | Worktree/Local、短路径、Junction 共享、`copyFiles`、槽位端口、库 Schema 变量 | FR-1.2–1.4 |
| 进程治理 | Windows Job Object 进程树回收、安全删除、孤儿 Worktree 对账 | FR-1.5 |
| ACP 编排 | 单外部 ACP Agent、`initialize/new/prompt/cancel/load`、v1/v2 归一化 | FR-3.1–3.3 |
| 事件与状态 | 9 类事件、`events(seq)`、WS 增量续传、五态状态机 | FR-4.1–4.3 |
| 安全审批 | 四级裁决、`operator_policies` / `session_grants` 分表、反静默、Elicitation | FR-4.2、安全矩阵 |
| 审查闭环 | 三态 Diff、行级批注打包、Checkpoint 回滚、Commit、`Open in IDE` | FR-5.1、5.2、5.6、6.1 |
| 验收门禁 | `.vela.yaml` `fast/full` + `when` 路径过滤、日志回显 | FR-5.3（P0 部分） |
| 前端 | 单侧栏、对话流、工具折叠、审批卡、双栏 Diff/Verify、命令面板（基础） | FR-4.x、NFR-6 |
| 审计与 CLI | Flight Recorder 基础落库、`vela start/stop/status` | FR-8.1 |

### 2.2 本期明确不做

- 自研 Vela Agent 内核、多厂商模型路由、`/status`、`/compact`、统一 MCP Client。
- Tauri 2 桌面壳、系统托盘、原生 Toast、任务栏角标、WSL 双环境。
- Mission Control 宽屏看板、`Vela | Agents` 双模式、多任务并行看板。
- `.vela/hooks/` 自愈、证据型 Artifacts、Markdown 记忆库、成本账本、Automations、Design Mode。
- 多引擎注册市场、跨 Agent Handoff、多模型竞速、语义冲突检查。
- `vela doctor` 完整环境体检（V0.2）。

## 3. 里程碑与依赖

总估算：**单人全职 25–36 人日（约 5–7 周）**；按每天 4 小时投入约 9–13 周。每个里程碑是硬门禁，验收不过不进入下一阶段。

### M0 — 平台 PoC（1–2 人日）

| 编号 | 任务 | 通过标准 |
| ----- | ----- | ----- |
| M0-1 | Job Object 强杀 | 子进程树全灭，删目录 0 次 `EBUSY` |
| M0-2 | Junction 共享 `node_modules` | Vite HMR + `tsc` 正常，无重复实例 |
| M0-3 | 真实 ACP 子进程双工 | `initialize → session/new → prompt → permission` 全通，UTF-8 无乱码 |
| M0-4 | SQLite WAL 并发 | 5 任务 × 50 events/s 写入 + `after_seq` 查询，0 次 `SQLITE_BUSY` |
| M0-5 | 浏览器 5 路流式 60fps | 5 路并发 + 2,000 行 Diff 切换不掉帧 |

**产出**：`docs/poc-report.md`（结论、选型、失败复现步骤），并据此确定 Job Object 实现方式（N-API 插件或辅助二进制）。

### M1 — 底座与隔离（6–8 人日）

依赖 M0。目标：不接 Agent 也能用 CLI 并发建/删 Worktree。

| 编号 | 任务 | 交付物 | 验证方式 |
| ----- | ----- | ----- | ----- |
| M1-1 | `protocol` 契约 | 枚举、事件 payload、REST/WS DTO、手写类型守卫 | 单测覆盖 9 类事件序列化 |
| M1-2 | SQLite 初始化 | `001_init.sql` 校验 + 迁移执行器 + 4 条 PRAGMA | 临时库建表、外键与唯一索引测试 |
| M1-3 | 单实例与鉴权 | 锁文件、`X-Vela-Token`、Origin 白名单、`/health` | 双开被拒；无 Token 401；非法 Origin 403 |
| M1-4 | `.vela.yaml` 解析 | 深合并 local、可执行段哈希、禁用 `target/` `build/` | 单测：合并优先级、危险共享目录拒绝 |
| M1-5 | 槽位与端口 | 事务取槽位、TCP 探测顺延、`ports_json` | 并发 10 任务端口零冲突 |
| M1-6 | Worktree 创建 | 8 位 ID、短路径、`git fetch/add`、Junction、`copyFiles` | 真实仓库建 3 个 Worktree，路径与文件断言 |
| M1-7 | 进程树与删除 | Job Object 封装、停止序列、`worktree remove`、孤儿对账 | 20 轮建删循环 0 `EBUSY` |
| M1-8 | daemon 骨架 | Fastify 路由、统一错误体、三类轮转日志 | 接口冒烟 + 日志落盘 |
| M1-9 | CLI 最小集 | `vela start/stop/status` | 冷启动 `< 1s` 就绪 |

**里程碑验收**：CLI 在真实 Java/TS 仓库并发起 3 个 Worktree，端口不撞、杀任务无残留、重启后能识别孤儿并清理。

### M2 — ACP 编排、事件流与安全（6–8 人日）

依赖 M1。

| 编号 | 任务 | 交付物 | 验证方式 |
| ----- | ----- | ----- | ----- |
| M2-1 | `AgentAdapter` | `start/resume/sendPrompt/cancel/respond*`、spawn 强制 UTF-8 | Mock ACP 服务端单测 |
| M2-2 | 能力协商 | `initialize` 版本与 capabilities 分流 v1/v2 | 两套报文夹具测试 |
| M2-3 | 事件归一化 | 9 类事件落库 + WS 推送 | 事件顺序、字段快照测试 |
| M2-4 | WS 续传 | `after_seq` 分批 200、`sync.complete`、15s 心跳 | 断线 3 次补齐无缺口 |
| M2-5 | Policy Evaluator | L3→档位→L0/L1→审批四步、规则名透传 | 规则矩阵表驱动测试，L3 永不 Ask |
| M2-6 | 审批与 Elicitation | 挂起 Promise、`/decide`、`/respond`、会话放行只写 `session_grants` | 分表隔离测试 + 超时恢复 |
| M2-7 | Checkpoint | 临时索引 `write-tree/commit-tree/update-ref` | 不污染暂存区；回滚后文件一致 |
| M2-8 | 三态 Diff | `git diff base_ref` + 未追踪文件、2,000 行截断 | 夹具仓库四类变更全覆盖 |
| M2-9 | 异常兜底 | 子进程崩溃/超时/孤儿检测、一键重启 | 杀进程后状态与事件正确 |

**里程碑验收**：接 1 个真实外部 ACP Agent，浏览器外（脚本）跑通流式输出、L1/L2 审批、L3 硬拦截、Checkpoint 回滚。

### M3 — 前端骨架与对话闭环（6–8 人日）

依赖 M2 的事件契约（可先用 Mock 事件并行开工）。

| 编号 | 任务 | 交付物 | 验证方式 |
| ----- | ----- | ----- | ----- |
| M3-1 | 前端工程化 | Vite + Vue 3 + Tailwind + `shadcn-vue` + Token 变量 + ESLint/Vitest | `pnpm --filter @vela/web build` 通过 |
| M3-2 | 应用壳 | 单侧栏（`220px` 可收起）、任务分组、环境标识（暂只 Windows） | 组件测试 + 视觉走查 |
| M3-3 | 运行时 Store | `useRuntimeStore`、WS 客户端、指数退避、`last_seq` 持久化 | 断网重连单测 |
| M3-4 | 帧级批渲染 | `requestAnimationFrame` 合并 `message.delta`、`shallowRef` | 5 路模拟流式 60fps |
| M3-5 | 对话流 | TanStack Virtual、工具折叠行、贴底吸附与“回到底部” | 长会话滚动测试 |
| M3-6 | 输入框 | `@` 文件引用、`/` 命令（V0.1 仅 `/compact` 占位与本地命令）、附件粘贴 | 交互单测 |
| M3-7 | 审批卡 | 暖奶油卡、三选项、`Enter/Esc`、L3 规则名与原因 | 键盘流 E2E |
| M3-8 | 五态与角标 | 任务状态、`NEEDS_YOU` 置顶、未读角标 | Store 单测 |

**里程碑验收**：浏览器内完成“建任务 → 看流式输出 → 审批 → 任务进入 `READY_FOR_REVIEW`”。

### M4 — 审查、验收与交付闭环（6–8 人日）

依赖 M3。

| 编号 | 任务 | 交付物 | 验证方式 |
| ----- | ----- | ----- | ----- |
| M4-1 | 双栏工作台 | `ResizablePanelGroup`、`Diff/Verify/Shell` 三 Tab | 拖拽与快捷键 `Ctrl+\` |
| M4-2 | Diff 面板 | 文件树、统计、懒加载、大文件折叠 | 2,000 行夹具不卡顿 |
| M4-3 | 行级批注 | 行号锚点、暂存队列、Markdown 打包回传 | 打包格式快照测试 + 回传后面板清空 |
| M4-4 | Verify 面板 | 执行 `fast/full`、`when` 过滤、`verify.result` 流式日志 | 改前端不跑后端命令 |
| M4-5 | Checkpoint 回滚 | 轮次列表、二次确认、回滚后刷新 Diff | 回滚后工作区与事件一致 |
| M4-6 | 信任门禁 | 首次打开仓库预览可执行段、信任后写哈希 | 改哈希重新触发 |
| M4-7 | 交付与逃生 | 一键 Commit、`Open in IDE`、复制路径 | 真实仓库提交成功 |
| M4-8 | 命令面板 | `Ctrl+K` 跳任务/审批/收起侧栏（基础项） | 纯键盘走查 |

**里程碑验收**：浏览器内跑完“派任务 → 看板审批 → 写 2 条 Diff 批注回传 → Agent 修改 → Verify 通过 → Commit”。

### M5 — 端到端验收与硬化（3–5 人日）

| 编号 | 任务 | 通过标准 |
| ----- | ----- | ----- |
| M5-1 | 真实仓库全流程 | Java/Spring + Vue/Vite 完成 1 个功能，DoD 1 通过 |
| M5-2 | 安全回归 | 规则矩阵全绿；L3 无一次放行；审批不写全局表 |
| M5-3 | 断线回归 | 刷新/断网/daemon 重启各 3 次，事件零丢失 |
| M5-4 | 性能与资源 | 5 路模拟流式 60fps；`velad` 空载内存记录基线 |
| M5-5 | 文档与错题 | README 启动步骤、`.vela.yaml` 示例、`LESSONS.md` 复盘 |

## 4. 包级任务边界

| 包 | 本期职责 | 禁止事项 |
| ----- | ----- | ----- |
| `packages/protocol` | 纯类型、枚举、DTO、类型守卫 | 不引数据库/网络框架，不出现 Node API |
| `packages/worktree-win` | 短路径、Junction、Job Object、三态 Diff、Checkpoint | 不读写 SQLite，不装配 HTTP |
| `packages/velad` | 路由、鉴权、事件账本、策略、ACP 编排、验收执行 | 不直接拼 Windows 平台命令（走 `worktree-win`） |
| `packages/cli` | 启停、状态、最小体检 | 不重复实现 daemon 业务 |
| `apps/web` | UI、状态、渲染 | 不直连 ACP、不读本地文件、不引 Node API |

## 5. 关键契约（实现时不得漂移）

1. **单一真相源**：前端只消费 9 类归一化事件；ACP 原始报文不出 `velad`。
2. **事件续传**：`events.seq` 单调递增；重连先补历史再切实时；`sync.complete` 前不渲染实时帧。
3. **审批分表**：审批响应只写 `session_grants`；`operator_policies` 仅由本机操作者维护。
4. **反静默**：`Ask/Deny` 必须带 `ruleName + reason` 事件；超时也要落事件并恢复状态。
5. **Checkpoint 无污染**：临时 `GIT_INDEX_FILE`，不碰用户暂存区与历史。
6. **路径与编码**：Worktree 固定 `%USERPROFILE%\.vela\wt\<8位ID>`；所有子进程 `UTF-8`；`.vela.yaml` 可执行段必须哈希。
7. **端口槽位**：`slot` 唯一索引 + TCP 探测顺延；释放时置 `NULL` 并执行 teardown。

## 6. 风险与应对

| 风险 | 影响 | 应对 |
| ----- | ----- | ----- |
| Job Object 无成熟 Node 方案 | M1 阻塞 | M0-1 先做；必要时写最小 N-API 插件或 Rust 辅助 exe，禁止用 `taskkill /T` 冒充 |
| 外部 ACP Agent 行为不一致 | 审批/取消失效 | 只选 1 个通过 PoC 的 Agent；适配层加能力探测与超时兜底 |
| Diff/大文件拖垮前端 | 60fps 不达标 | 服务端截断 + 虚拟滚动 + 单文件懒加载，2,000 行硬阈值 |
| SQLite 并发写锁 | 事件丢失/卡顿 | WAL + busy_timeout + 单写队列；M0-4 压测 |
| 范围回弹（自研内核/桌面壳） | 延期 | 以本文第 0、2 节为冻结范围，新增需求记入 V0.2 待办 |

## 7. 验收操作清单（M5 执行）

```powershell
pnpm install
pnpm -r typecheck
pnpm -r lint
pnpm -r test
pnpm -r build
pnpm --filter @vela/cli start
```

手工验收：

1. 注册真实仓库 → 信任 `.vela.yaml` → 新建 Worktree 任务。
2. 让 Agent 执行 `git push --force` 类 L3 操作，确认硬拦截且卡片显示规则名。
3. 在 Diff 两行写批注 → 打包发送 → 确认 Agent 收到结构化 Markdown。
4. 回滚到上一 Checkpoint → 确认 Diff 与文件恢复。
5. 刷新浏览器 3 次 → 确认输出与挂起审批全部补齐。
6. 删除任务 → 确认端口释放、目录删除、0 次 `EBUSY`。

## 8. 交付节奏建议

- 每个里程碑结束打一个 `0.1.10xx` 标签，保留可回退点。
- 里程碑内按“契约 → 服务端 → 测试 → 前端”顺序推进，前端可用 Mock 事件并行。
- 每次返工按 `AGENTS.md` 第 5.5 条更新 `LESSONS.md`。
