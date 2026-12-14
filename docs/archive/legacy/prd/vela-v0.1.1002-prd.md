# Vela v0.1.1002 产品需求 — 完整 Web 闭环

范围以 [1002 路线](../../../roadmap/v0.1.1002.md) 为准。本版从 Windows 本机 Web 开发者预览出发，让独立全栈开发者在浏览器中完成「选仓库 → 建任务 → 对话和审批 → 审查 → 验证 → 本地提交」。刷新、断网后不用重建任务；daemon 重启后能辨认中断位置，不擅自重放操作。

## 功能需求

| 编号 | 用户能力 | 完成条件 |
| --- | --- | --- |
| W1 工作区 | 注册多个 Git 仓库、设置默认基线、选择 `Worktree` 或 `Local`、发现并纳管同仓的外部 Worktree | 隔离任务和端口；合并 `.vela.yaml` / `.vela.local.yaml`；目录共享优先用 Junction，失败时拷贝并提示；只复制白名单文件；禁止共享编译输出；将端口和 Schema 变量注入任务。外部或本地目录不因删除任务被删除。 |
| W2 信任与对话 | 在执行前预览配置和命令，配置变化后重新确认；自检本地选定的单 ACP Agent | 协商 ACP v1/v2 能力并展示限制；结构化 Elicitation 可回答或取消；支持 `@` 工作区文件、`/` 本地命令和粘贴附件；不支持的能力给出原因，不静默降级。 |
| W3 恢复 | 刷新或断网后接续转录、审批与状态；进程异常退出后能继续下一轮 | 消费 9 类归一化事件和五态任务；历史 200 条一批、`sync.complete` 后实时、15 秒心跳与退避重连。恢复 ACP 会话时重传系统提示、MCP 配置和附加目录；未完成操作不重跑。缺失、孤儿和端口冲突可定位。 |
| W4 审批与审计 | 按任务档位审阅风险，追溯决定和执行结果 | L0 自动放行，L1 可单次或会话放行，L2 只允许单次，L3 硬拒绝；`Ask`/`Deny` 显示规则名和原因，超时取消等待但不放行。会话授权不写全局规则。有 Flight Recorder、系统/ACP/Git/验收日志和站内未读，浏览器通知须主动开启。 |
| W5 写入能力边界 | 在建任务之前知道 Agent 的哪些写入真正由 Vela 审批 | 需要 Vela 前置审批的档位仅接受经验证的适配器路径；不能确认写入覆盖时拒绝启动并显示原因。不能用项目设置中的 `Write` 规则或 ACP 自报能力替代证据。 |
| W6 审查交付 | 在 `Diff / Verify / Shell` 抽屉读变更、验证并提交 | Diff 有文件树、大文件按需读取和真实行号；多条批注只发一轮；任意历史轮次可选 Checkpoint，回滚保留真实暂存区；提供复制路径、IDE 打开和本地提交。`Shell` 只读，不接受终端输入。 |
| W7 验证 | 运行 `fast` 或 `full` 并看结果 | `when` 按真实 Git 变更路径过滤，包含跳过原因、流式输出、最终状态与失败信息。 |
| W8 Web 发布 | 从版本化的本机入口启动 Web，不依赖 Vite 开发服务器 | 可复用 Web 构建产物；保留 loopback、一次性引导、内存 Token、Origin 和 REST/WS DTO；提供应用内命令面板、键盘操作、长转录虚拟化、仅贴底时跟随及帧级合批。浏览器刷新或 daemon 轮换 Token 后可重新引导，页面自身不持久化 Token。 |

## 验收与不做

- 在真实 Java/Spring + Vue/Vite 仓库从发布入口交付一个功能：端口、Junction/HMR、类型检查、配置重新信任、L3 拒绝、会话分表、两条行批注、历史回滚、`fast/full` 与本地提交逐项留证。在没有项目级 `Write` 规则时用实际适配器复验执行前询问、拒绝文件不动、单次允许产生 Diff，并确认未知适配器被拦截。
- 刷新、断网、daemon 重启各 3 次；对比 `seq` 和审批结果无丢失/重复；检查异常恢复、孤儿与端口释放；并发建 3 个真实 Worktree 并检查 10 个槽位端口无冲突。
- 5 路模拟流、2,000 行 Diff 目标 60fps；任务切换、工具展开、审批卡本地响应 `< 100ms`；daemon 就绪 `< 1s` 并记录空载内存；SQLite WAL 在且仅在 5 个任务各 `50 events/s` 加并发增量查询负载下要求无 `SQLITE_BUSY` 且单次写入 `< 5ms`。
- 四项 pnpm 门禁加中文路径、中文命令输出、Diff 换行、Worktree 路径 `< 60` 字符的回归，更新 README、配置示例和复盘。
- 可选 Herdr Core 观察 PoC 本次未开展；它独立于 Web DoD，不阻塞本机 Web 验收，也不代表候选提交已通过。
- 只交付本机 Web 预览。Windows 受管 Worktree 正式发布必须等 [1003](../../../roadmap/v0.1.1003.md) Job Object 与 20 轮原生验收；不以 Web 测试代替。完整自研指令和交互终端归 [1004](../../../roadmap/v0.1.1004.md)，自动自愈、验收产物和事件钩子归 [1005](../../../roadmap/v0.1.1005.md)。
- Herdr Core 为可选、独立 PoC，不属于 Web 门禁。若启动 PoC，须在 Windows x64 验证只读本机命名管道快照、不可用降级及零操作副作用；固定通过实测的完整 SHA，不把候选提交当成通过记录。

实现见 [详细设计](../design/vela-v0.1.1002-detailed-design.md)，验收步骤见 [实施计划](../plan/vela-v0.1.1002-implementation-plan.md)。

### `.vela.yaml` 最小示例

```yaml
version: 1
worktree:
  sharedDirectories: [frontend/node_modules]
  copyFiles: [frontend/.env.local]
isolation:
  ports:
    BACKEND_PORT: { base: 18080 }
  env:
    SERVER_PORT: "${BACKEND_PORT}"
    DB_SCHEMA: "vela_${VELA_TASK_ID}"
verify:
  fast:
    - name: Vue types
      cwd: frontend
      when: [frontend/**]
      run: pnpm typecheck
      timeoutSec: 120
```

`copyFiles` 只复制文件；`sharedDirectories` 优先 Junction，失败时复制并在转录提示。任务变量不能覆盖 `PATH`、`NODE_OPTIONS`、`CLAUDE_*`、`ANTHROPIC_*` 或 Vela 启动变量。
