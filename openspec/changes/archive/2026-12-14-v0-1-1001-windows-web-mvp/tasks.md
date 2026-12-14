## 1. 底座与隔离

- [x] 1.1 建立 `packages/velad`：Fastify + SQLite（WAL）+ 锁文件防双开，仅监听 `127.0.0.1`
- [x] 1.2 实现 REST `X-Vela-Token` 校验、WS 握手 Token 与 `Origin` 校验
- [x] 1.3 提供 CLI `start` / `stop` / `status`
- [x] 1.4 实现单仓注册、`base_ref` 选择与显式信任门禁
- [x] 1.5 在 `%USERPROFILE%\.vela\wt\<short-id>` 创建受管 Worktree
- [x] 1.6 停止任务时回收本任务进程并校验端口、句柄与 Git 状态
- [x] 1.7 未信任仓库冻结 `.vela.yaml` 可执行段、`.vela/hooks/` 与第三方 `SKILL.md`
- [x] 1.8 执行前校验信任状态与配置哈希，执行相关变更后要求重新确认

## 2. ACP 编排与安全

- [x] 2.1 定义 REST/WS DTO 与 `AcpAgent` / `AgentCallbacks` 边界
- [x] 2.2 接入真实外部 ACP Agent，跑通 `initialize`、`session/new`、`session/prompt`
- [x] 2.3 实现显式审批回调与取消
- [x] 2.4 支持 `VELA_AGENT_COMMAND` / `VELA_AGENT_ARGS` / `VELA_AGENT_ENV` 配置，未配置时回退 Mock
- [x] 2.5 实现 Policy Evaluator，`Ask` 与 `Deny` 透传规则名与原因，L3 硬拒绝
- [x] 2.6 `operator_policies` 与 `session_grants` 物理分表，审批响应只写会话授权
- [x] 2.7 全链路 UTF-8，覆盖中文路径、中文文件名与中文命令输出
- [ ] 2.8 收口外部 Agent 默认写入审批覆盖（未核验：未设置项目级 `Write` 规则时复现 0 条审批请求）

## 3. 事件流

- [x] 3.1 归一化事件按单调 `events.seq` 持久化到 SQLite
- [x] 3.2 WS 携带 `after_seq` 时先重放 `seq > after_seq` 的未确认事件
- [x] 3.3 前端只消费归一化事件与 `events.seq`，不解析 ACP 原始报文

## 4. 审查与交付

- [x] 4.1 展示相对 `base_ref` 的已提交、已暂存、未暂存与未追踪 Diff
- [x] 4.2 支持在任务内完成本地提交，提交落在 Worktree 分支
- [x] 4.3 Diff 与提交以真实 Git Worktree 为真相源，不依赖 ACP 文件回调

## 5. 前端工作台

- [x] 5.1 `apps/web` 按 `DESIGN.md` 实现单侧栏可收起布局
- [x] 5.2 工具调用以无边框内联折叠行呈现
- [x] 5.3 审批卡显示规则名与原因，提供允许与拒绝
- [x] 5.4 基础 Diff 视图
- [x] 5.5 一次性引导码授权，Token 只存内存，不进 URL 与浏览器存储

## 6. 验收与发布

- [x] 6.1 `pnpm test` 全量通过（58/58）
- [x] 6.2 浏览器鉴权验收脚本通过（`accept-web-auth.mjs` 12/12）
- [x] 6.3 在真实仓库完成一次实测：注册 → Worktree → 提示词 → 审批 → Diff → 本地提交
- [x] 6.4 产出 Windows x64 便携预览包 `v0.1.1001-preview.1`，5 个 TypeScript 包接入 lint 门禁
