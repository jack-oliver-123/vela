# Vela v0.1.1001 PoC 报告（M0-3 真实 ACP 子进程双工）

- 日期：2026-12-11
- 分支 / 基线：`legion/charlie-1001` @ `876cf7e`（`feat/v0.1.1001-core`）
- 结论：**真实外部 ACP Agent 端到端验收阻塞**。本机没有可直接以 ACP stdio 启动的真实 Agent，且未获得安装/登录/使用凭据的明确授权。已用内置 Mock ACP 子进程完成内部链路验证，下面所有 Mock 结果都**不等同于真实 ACP 验收**。

## 1. 环境

- OS：Windows 11 Pro for Workstations 10.0.26300，`win32 x64`
- Node：`v24.16.0`；pnpm：`9.15.0`；Git：`2.56.1.windows.1`；Vitest：`5.1.2`
- 验收前 `127.0.0.1:47810` / `15173` 均无监听（无运行中的 `velad`）
- 凭据：未读取、未输出任何 token 或凭据；未读取 `~/.vela/velad.lock.json` 的 token 字段
- 仓库：`C:/Code/vela-charlie-1001`（独立 worktree）

## 2. 真实 ACP Agent 可用性核对（阻塞证据）

| Agent | 已安装版本 | ACP stdio 证据 |
| ----- | ----- | ----- |
| `claude`（Claude Code） | `2.1.337` | `claude --help` 无 `acp` / `stdio` / `protocol` 入口；未安装 `claude-code-acp` 适配器 |
| `codex`（OpenAI Codex CLI） | `0.175.0` | 仅提供 `app-server`（自有协议），不是 ACP；未安装 `codex-acp` 适配器 |

- PATH 未找到 `gemini`、`opencode`、`kiro`、`claude-code-acp`、`codex-acp` 等 ACP Agent/适配器。
- `npm ls -g --depth=0` 仅有 `@anthropic-ai/claude-code@2.1.337`。
- 结论：本机没有可直接通过 ACP stdio 启动的真实 Agent。安装适配器或登录真实 Agent 会引入网络、订阅与凭据，且本轮未获得针对该动作的明确授权，因此不伪造外部验证。

## 3. 已实际执行并观察到的内部验证（Mock ACP，非真实验收）

执行命令与结果：

```
pnpm -r typecheck   # 6/6 workspace projects Done
pnpm -r test        # protocol 4, worktree-win 4, velad 14, cli 8 全通过；web 无测试文件
pnpm -r build       # 全部 Done（含 apps/web vite build）
pnpm -r lint        # 目前为占位 echo，全部 Done
```

具体观察：

- **initialize / session/new / session/prompt**：`runtime.test.ts` 的 “streams normalized events and creates a checkpoint through a real child process” 通过 `@agentclientprotocol/sdk` 启动真实 stdio 子进程（Mock Agent），观察到 `message.delta`(agent)、`tool.call`、`tool.result`、`checkpoint.created`，最终状态 `READY_FOR_REVIEW`；中文提示与输出全程 UTF-8 无乱码。
- **cancel**：`AcpAgent.cancel()` 已通过 ACP `session/cancel` 通知接线；Mock 在取消前即完成，**未观察到对长任务的实际中断**，此项仍待真实 Agent 验证。
- **审批 L1**：`runtime.test.ts` 的 “routes an L1 approval to session_grants only and audits the decision” 观察到 `permission.request` 携带 `riskLevel=L1`、`ruleName`、`reason`、`allowSessionOption=true`；用户选择 `allow_session` 后只写 `session_grants`，`operator_policies` 的 id 集合前后完全一致；`audit_logs` 记录最终 `allow_session` 决策。
- **审批 L3**：`policy.test.ts` 的 “hard-denies force push even when a matching session grant exists” 观察到 `Deny` + `ruleName=L3_FORCE_PUSH` + 原因，且不会被会话授权覆盖。
- **三态 Diff**：`runtime.test.ts` 的 “reports four-state diff and commits on the worktree branch” 在真实 Git Worktree 中同时观察到已提交修改、已暂存、未暂存与未追踪文件（`README.md`、`staged.txt`、`untracked.txt`）。
- **本地提交**：同一测试中 `runtime.commit()` 返回 40 位 SHA，工作区 `HEAD` 与该 SHA 一致，当前分支等于任务分支，主分支 `main` 未移动。
- **Teardown**：`teardown.test.ts` 的 “stops and releases the slot once, makes a dirty cleanup retryable, and retains the branch and transcript” 通过正常 HTTP API（Fastify inject）观察到：脏工作区并发 DELETE → `409/409` 且保留 worktree；slot 释放；新任务复用该 slot；提交后并发 DELETE → `204/204`，第三次 → `204`；目录删除、分支与事件历史保留；torn-down 后再 prompt → `409`。
- **信任与冻结**：`runtime.test.ts` 的 “freezes executable config and hooks before trust and re-checks the hash” 观察到未信任时 `createTask` 抛 `not trusted`，`.vela/hooks/` 与第三方 `SKILL.md` 均未被执行；信任后可用；修改 `.vela.yaml` 可执行段后哈希变化，再次要求信任。
- **鉴权与重放**：`server.test.ts` 观察到无 Token → `401`、非法 Origin → `403`、`after_seq` 单调重放；task DELETE 后 slot 置 `NULL`、状态 `SLEEPING_DONE`、事件历史仍可读取。
- **usage_ledger**：仅 `001_init.sql` 建表，无任何读写路径（`grep` 证据），符合“本版只建”。

## 4. 仍缺的真实验收证据

1. 真实 Agent 的 `initialize` 协商结果（`protocolVersion` / capabilities）、`session/new` 返回的 `externalSessionId`、`session/prompt` 流式转录。
2. 真实 Agent 触发的 `session/request_permission` 审批回调与 `session/cancel` 实际中断。
3. 在一次性测试仓库中，用真实 Agent 产生真实 Git Diff 并完成本地提交的实际观察。
4. 真实 Agent 的审批选项形状（`allow_always` / `allow_once` 等）与 Vela `PermissionChoice` 的映射。
5. 提供已安装且获授权的 ACP Agent（或授权安装 `claude-code-acp` / `codex-acp`）后，按 `docs/plan/vela-v0.1.1001-implementation-plan.md §7.1` 重跑真实链路。

## 5. 与 Delta 的前端联调边界（仅记录，未改 `apps/`）

- **1001 链路**：浏览器 `http://127.0.0.1:15173` → Vite dev 代理 → `VELA_URL`（默认 `http://127.0.0.1:47810`）。生产/同源静态发布不属 1001（属 1002 “Web 发布入口”），1001 只承诺 dev 代理链路。
- **REST**：代理从 `~/.vela/velad.lock.json` 读取 token 并注入 `X-Vela-Token`（`apps/web/vite.config.ts`）；浏览器端 `fetch` 使用相对路径，不持有 token。
- **WS**：浏览器只请求子协议 `vela`；代理注入 `Sec-WebSocket-Protocol: vela, token.<token>`，服务端从该头提取 token。`after_seq` / `task_id` 只出现在 query，token 不在 URL。
- **Origin**：服务端白名单 `tauri://localhost`、`http://localhost:*`、`http://127.0.0.1:*`；非法 Origin → `403`。
- **Token 不落 URL / 本地存储 / 日志**：已核对 `apps/web` 仅持久化 `vela:last_seq` 与 `vela:review-open`，未发现 token 持久化；未发现 `token=` 查询参数。
- **注意（需 Delta 处理）**：Vite 代理硬编码 `homedir()/.vela/velad.lock.json`，不识别 `VELA_HOME`。若使用 `VELA_HOME` 隔离验收，Delta 侧需让代理读取对应路径，或改用 `VELA_URL` 并自行注入 token。daemon 侧不受影响（`lock.ts` 已支持 `VELA_HOME`）。

## 6. 待决分歧（需 lead 决定）

- 路线图 `docs/roadmap/v0.1.1001.md §7.1 step 4` 期望 `pnpm dev:velad` 的 stdout 输出 `{pid, port, token}`；本轮 brief 要求“不把长期 bearer 放在日志”。CLI 已不再输出 token，但 daemon `main.ts` 仍向自身 stdout 打印 token。建议移除 daemon stdout 中的 token（`0600` 锁文件仍是唯一来源），但这会偏离路线图的可观察项，未在确认前改动。
