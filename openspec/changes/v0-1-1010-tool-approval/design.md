## Context

`Core::request_approval` 已在 active 锁与 SQLite 事务内检查轮次、唯一待审项、策略和授权。`Core::decide` 提交前重查 L3，提交后取走 pending 并发送 oneshot。`interrupt_with_kind` 已能撤销待审项，但不知道是哪次工具调用。1009 注册表只描述风险；写入自行等待，创建和查询尚无统一入口。

## Goals / Non-Goals

**目标**：在副作用或跨任务读取前完成裁决，让一个调用只有一个结果，真实用户答复不能被模型或过期草稿替代。

**非目标**：不重建策略引擎、审批队列、表结构或会话生命周期；不做策略管理、外部聊天入口或 MCP 权限扩展；不改变 GUI 建任务。

## 复用检索

GitHub 检索词：`rust tool approval orchestrator session approval`、`opencode permission ask once always`；补查 `openai/codex` forks、`tokio oneshot timeout`、`rusqlite transaction`。下列链接固定调研快照，日期为 GitHub 返回的最近提交日；Windows 依据为发布资产或 CI，并非本地运行结论。

| 候选与固定 SHA | 许可证、维护与 Windows x64 | 取舍与红线 |
| --- | --- | --- |
| [Codex orchestrator](https://github.com/openai/codex/blob/f3db17136230eb1613c06906ee78aa6c13619c9f/codex-rs/core/src/tools/orchestrator.rs) | Apache-2.0；2026-12-21，连续提交；x86_64-pc-windows-msvc 发布包 | 协调自身工具运行时、沙箱及重试，不能在 Vela 事务内重查策略并写 events.seq；不引入第二个运行时。 |
| [Codex fork just-every/code](https://github.com/just-every/code/blob/dd8a84a21b04686e4b5c71fecba582d847d2b277/code-rs/core/src/codex.rs) | Apache-2.0；2026-10-29，前次 09-29，更新较疏；Windows x64 MSVC 可执行包 | 依赖 code_protocol 的 AskForApproval 与自身会话，不是可插入 Vela 分表事务的裁决器。 |
| [OpenCode permissions](https://github.com/anomalyco/opencode/blob/0b7a6afd9006c6ede669896d7c19ded4cbaae729/services/site/src/docs/v1/content/permissions.mdx) | MIT；2026-12-21，连续提交；windows-x64.zip | 借鉴人工确认分档，不沿用其配置或授权存储；外置服务无法与本地撤销、审计原子提交。 |
| [Tokio](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/.github/workflows/ci.yml) | MIT；2026-12-20，连续提交；windows-latest x64 CI | 复用锁定的 1.52.3 的 sync、time、rt，进程内等答，不增加常驻进程。 |
| [rusqlite](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/.github/workflows/main.yml) | MIT；2026-12-20，连续提交；x86_64-pc-windows-msvc CI | 复用锁定的 0.37.0 bundled 事务和 JSON 查询，保留分表与归一化事件。 |

不复制外部源码、不将锁定依赖切到调研 HEAD。复用仓内注册表、审批卡、Core 和现有依赖，只补齐分发、来源与结果关联。

## Decisions

### 1. 由 Core 持有唯一裁决权

保持 `matching_policy` 的 Deny > Ask > Allow；仅无策略时检查 `session_granted`，否则无授权时默认 `NATIVE_APPROVAL`。沿用 `session-{task}` 和 `info.session && policy.is_none()`，禁止把用户答复写回 `operator_policies`。显式 Ask 不因旧授权跳过。保持原 `decide(request, choice)`，内部调用私有 `decide_from(request, choice, DecisionSource)`；`Gui`、`BuiltinChat { task, turn }`、`Timeout { task, turn }` 由入口构造，不能反序列化来源。超时只能拒绝。提交时 L3 强拒覆盖用户选择和来源。

`request_approval_inner` 增加 `kernel_call: Option<&str>`；原入口及 MCP 指令独立构造的 Pending 均为 None。内核传 callId，Pending 保存其副本和申请 Instant；`Approval::request(db, kernel)` 只为 Some((turn, call)) 补事件字段。不能靠目标或请求前缀判断归属。active 锁内先按 request 找 pending，再核对文字和超时来源的任务、非 idle、Active.turn 和内核归属，失配不消费。超时未找到 pending 表示已有胜者，其余失配报 `审批已失效`。人工和超时拒绝写申请规则及对应原因，策略用提交时实际规则与原因。

### 2. 注册表分发而非每个 handler 自行决定

`Turn::tool` 写 call 后，在 `Result<Value>` 闭包内执行 `dispatch_probe`、`registry::lookup`、校验、批准和执行，外层统一发 result。使用同一条目的 risk/scope/handler，未定义组合报错，未注册工具仍走未知工具路径。1010 取代 1009「标记不产生门禁」，不改 1009 工件；跨任务读取优先于路线图的直读概括。

| 组合 | 预检、目标和执行 |
| --- | --- |
| Read / Workspace / File | read_file、glob、grep 原 `run_tool` 路径边界内直读。 |
| Read / Vela | 校验后单任务工具仅显式当前任务直读；其他任务 `kernel:{name}:task:{task}`，仅 approvals 可省略 task，目标 `kernel:vela_approvals:all`。列表按布尔 includePaths 分 `kernel:vela_tasks:summary` 和 `kernel:vela_tasks:paths`。批准前不取数据。 |
| Write / Workspace | 先校验 content，转换路径分隔符并 `safe_path`，按 `kernel:write_file:{path}` 批准。`write` 只接收预检参数。 |
| Write / Vela | 严格解析 Create，填当前 repo、`ENGINE_ID`，以紧凑 JSON 序列化三元组形成创建键，避免分隔符碰撞。相同值传 `Turn::create`，移除 `vela_tool` 的直接执行分支，保留 managed、无派发与不限量。 |
| Write / External | `mcp_call` 委托 Core 原有信任、摘要、参数和审批链；不增加第二次询问。 |

### 3. 等待不占锁，失败从已提交事件恢复

`Turn::approve(call, target, timeout)` 使用 `kernel-{callId}`，释放 workspace、active、db 后 `try_recv`。仅 Empty 时仿 `prompt_with_deadline` 建 Tokio current-thread runtime，限时 300 秒等待可继续接收的 `&mut receiver`。到期走 `decide_from` 后读唯一胜者回复；不把超时当成无条件覆盖点击。断开报 `审批已中断`，runtime 构建与事务错误向外传播。其他 Receiver 消费者不变。

仅 `allow_once`、`allow_session` 放行，批准后复核 active turn；创建、写入在 workspace 锁内再核对，写入复查目录和路径。拒绝按 task_id、kind=`permission.decision`、`json_extract(payload_json,'$.reqId')` 等值，`ORDER BY seq DESC LIMIT 1` 读 rule/reason，缺失报 `审批裁决记录缺失`，不重算策略。`failed` 的 outputPreview 和 `KernelWork::begin` 传给 `interrupt_with_kind` 的原因共用拒绝文本。保留 L3 系统消息。停止先撤销 pending 时同事务按 kernel_call 和 Instant 补唯一失败结果；旧轮次不得重复发事件。

### 4. 文字答复不是聊天消息

`decide_builtin_chat(task, turn, request, text)` 在 Core 精确解析三句；Local/WSL `operations!`、Tauri `vela_decide_builtin_chat` 和 Web `decideBuiltinChat` 只传四个字符串。无模型决定工具。`applyEvents` 仅从请求投影非空标识。`ChatView` 手动编辑时绑定任务、轮次、请求和文本；`approvalTextChoice` 仅决定主按钮，Enter 走同一路径。卡片按钮及快捷键保持 GUI。`App` 核对 transcript、草稿和 revision，成功才 `clearIfUnchanged`，失败经 run 提示。创建卡只解码展示，不重新编码授权目标。不追加 decision 消息或展示成功输出。

## Risks / Trade-offs

- 授权范围过宽 → 创建键按真实三元组，列表区分路径，测试换目标和会话；不使用通配会话授权。
- 旧草稿误批准 → 切任务、切卡、程序附加使绑定失效；Core 再校验，不依赖前端防线。
- 等待与停止死锁或重复结果 → 不持锁等待，事务先提交后通知，按调用统计唯一结果；短时限与并发答复测试。
- 1009 尚未归档 → 归档前核对 `tool-system` 基线，若已落入仅标记条款，先在 1010 补对应 MODIFIED 增量再同步，不能让两种相反约束并存。

## Migration Plan

无需数据迁移。先落 Core 和桥，再接桌面与 Web；旧事件缺关联字段仅用按钮。回滚须整套回退并停止内置工具运行，避免旧版直通创建或跨任务读取。发布前分别记录自动化、Linux/WSL 和 Windows CI 桌面证据；桌面验收使用真实 Tauri WebView2、Tauri IPC、临时 Git 仓库和确定性模型 fixture，不依赖真实模型调用或本地手动验收。
