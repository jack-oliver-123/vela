# Vela v0.1.1004 详细设计 · 原生多任务与 ACP 生态

[路线与 DoD](../../../roadmap/v0.1.1004.md) · [实施计划](../plan/vela-v0.1.1004-implementation-plan.md) · [PRD](../prd/vela-v0.1.1004-prd.md)

本文描述目标契约，不代表功能已交付。基线为 [1003 原生候选包](../../../release/v0.1.1003-native-preview.1.md)，不是 Tauri preview.1。沿用 `apps/native`（GPUI Kit）、`crates/vela-core`（Rust + SQLite WAL）、`vela-native.exe`（Windows Job Object）。不改旧 Web 数据库，不引入第二套状态机。界面延续 [五态稿](../../../design/mockups/README.md) 和 [视觉规范](../../../../DESIGN.md) 的布局、配色与交互。

## D1 · 窗口不是任务的所有者

窗口事件 → 原生桌面动作 → Core 命令 → SQLite 事件和任务投影 → 界面、角标、通知。关闭按钮与 Alt+F4 只隐藏已成功注册托盘的主窗口；恢复显示原窗口，不重新 `Core::open`、不重建会话。托盘提供打开、通知开关和显式退出；安装失败要显示原因并保留正常关闭，不能让进程不可达。退出释放热键和图标，Job 负责进程树回收。

- `Ctrl+K` 打开命令面板，`Ctrl+B` 切换单侧栏，`Ctrl+\` 切换当前任务的审查区。系统热键先唤起窗口；冲突逐键报告，保留窗口内入口。Enter/Esc 绝不注册为系统热键。只有前台明确聚焦的审批卡能批准一次/拒绝，不从任务排序猜测焦点，不处理长按重复或输入框回车。
- 角标由未决请求集合派生，最后一条解决后清除。首次同步只建基线；只为后台新增请求发固定文案 Toast，同一请求不因重绘、切换任务或恢复而重发。关闭通知不影响角标、请求或审计。通知不含仓库、命令、路径、凭据或正文。系统 API 失败不回滚业务事务。
- 同一请求的 `permission.request` 与 `NEEDS_YOU` 在同一事务提交；`permission.decision` 与后继状态同理，提交后才唤醒等待方。请求按 `taskId + reqId` 归属，不重复决策。停止或中断要留下拒绝原因。隐藏不是退出；重启沿用中断恢复，清会话授权、结算未决审批，不重放写入和命令。

## D2 · 事件与并发边界

`events.seq` 全局递增，任务间允许跳号。任务投影以 `WHERE task_id=? AND seq>? ORDER BY seq` 增量消费，应用成功才推进自己的游标。切换任务时不可借用别的游标、草稿或批注。`revision` 只负责唤醒，不充当游标。总览按 `NEEDS_YOU` 置顶，专注态虚拟化长列表；Git Diff 从真实工作树按需读取，异步结果按任务和版本丢弃过期值，不在每个文本块上执行 Git。读取错误保留上次有效视图并显式报错。

一次刷新先读完本批任务的增量事件，再更新投影和未决审批集合。首次同步只建立通知基线。同步失败不确认 `revision`，即使版本不再变化也自动重试；从 250 ms 开始翻倍，最长 4 s，成功后重置。未选中的休眠任务延后到选中或唤醒时补读。

| 生命周期 | 持久化与资源约束 |
| --- | --- |
| 创建/唤醒 | 先校验引擎、信任哈希、目录归属和分支；在工作区锁内选唯一非空 `slot`，排除已分配及实际占用的端口。分配失败不启动进程、不抢占已有任务。 |
| 运行/审批/验收 | 每任务一个执行权。Agent、Verify、终端和 MCP 使用任务工作目录、隔离环境与 Job 启动器；不能持有数据库锁等待 IPC 或用户审批。检查点使用 `refs/vela/checkpoints/<task>/<turn>`。 |
| 停止/休眠 | 停止接收指令，结算审批、队列和运行轮；终止并等待 Job，核验端口。停止保留槽位；休眠设置 `SLEEPING_DONE`、`slot=NULL`、清空端口映射，保留路径、分支、未提交文件和历史。清理失败保留资源记录。 |
| 归档 | 仅对归属明确、分支匹配且干净的受管树执行非强制 `git worktree remove`。成功后清空路径和槽位，历史可查。用路径是否保留区分休眠与归档，不能只按 `slot IS NOT NULL` 查任务。 |

归档前记录 `worktree.archive_started`，绑定仓库、路径、分支和 HEAD。若 Git 移除成功而数据库提交失败，重试或启动时只做核对：目录已消失、分支指向未变、Git 不再登记该路径或占用该分支、端口空闲，才补记归档。没有证据或归属不明时保留资源记录；恢复过程不执行删除。

运行中追加指令带独立 ID。支持 Steer 的引擎确认接收后记录当前轮；不支持则提示用户选择排队，不能伪装成功。Queue 按入队序号 FIFO，在前轮结束且执行权释放后取一条。`prompt.queued` 表示排队，`prompt.dispatching` 表示开始交接，带 `queueId` 的用户 `message.delta` 表示本地发送已记账，不代表引擎已执行。停止、取消或中断时，未交接的记为 `prompt.cancelled`，已开始交接但无发送记录的记为 `prompt.delivery_unknown`，均不自动重发。终端抽屉独立于只读日志，按任务绑定交互进程、输入、输出与尺寸；休眠前必须关闭。

终端由 `vela-native.exe terminal` 建立 Windows ConPTY，父进程 ID 随启动传入，并由同一 Job Object 约束 shell 及其子孙进程。主程序退出或 Job 关闭时整棵树终止；终端只允许在已唤醒、目录存在且受管树归属/分支校验通过的任务上打开。每个任务最多一个终端，输入输出 UTF-8，ANSI 由 `vt100` 解析成可读屏幕；尺寸变化同时更新解析器和 ConPTY。停止、关闭或 Core 退出要释放进程与句柄，打开/关闭写审计事件。当前界面输入按行发送并支持 Ctrl+C、清屏，尚未模拟方向键和全屏 TUI 的原始按键流。

## D3 · 引擎准入与共享工具

1. 引擎以显式 ID 选择，已有任务绑定原引擎。模拟模式单独标注。自研内核保持 System Prompt → 固定排序工具 Schema → AGENTS.md 稳定前缀，动态上下文只附在最新 user 消息尾部。
2. 外部 ACP 以实际程序版本、摘要和能力结果准入。创建前用隔离夹具检查写入是否先请求审批、拒绝后文件是否未变；未知、超时、摘要变化或绕过审批均拒绝，显示原因且不分配工作树。JSON-RPC stdio 强制 UTF-8；`session/new`、`load`、`resume` 一并传 `systemPrompt`、`mcpServers` 和 `additionalDirectories`。只有 `session/load` 或 `session/resume` 成功才记录 `restored=true`。原生恢复报错时，若支持系统提示且存在此前可见对话，则新建会话并回填历史，排除当前轮以免重复发送。会话 ID、`acp.recovered` 和 `restored=false` 的 `acp.session` 同事务提交。无法回退时显式报错，不继续向旧会话发送。界面只读归一化事件。
3. Serena、Playwright 为默认关闭的按仓库模板；只从已信任配置解析。Playwright 模板需发现可用的 CLI 与匹配浏览器，当前开发版实测依赖显式 `VELA_PLAYWRIGHT_CLI`、`PLAYWRIGHT_MCP_BROWSER` 和 `PLAYWRIGHT_BROWSERS_PATH`，自动发现仍是未交付项。内核和外部引擎共用经策略检查的工具入口。全局 `operator_policies` 的 `Deny` 优先于 `session_grants`，Ask/Deny 均返回规则名、原因和审计；响应审批不改全局策略。未证明可管控的外部工具不下发。
4. `vela-native.exe doctor` 分项报告 PATH、版本、摘要、登录态、MCP 运行时和 Job 能力，区分未配置、不可用、未验证与通过；不输出密钥、环境变量值或模型输入。

### 1004 开发版运行约定

- **内核进程**：仅由用户环境变量 `VELA_KERNEL_MODEL_COMMAND` 指向可信的纯推理程序绝对路径，`VELA_KERNEL_MODEL_ARGS` 为可选 JSON 字符串数组。不要配置能自行读写文件、执行工具的 Agent。Job Object 负责进程树回收，不提供文件系统隔离。未配置时明确显示本地工具模式。模型参数不能携带密钥。
- **单次请求**：UTF-8 stdin 写入一行 `[{"role":"system","content":"…"},…]` 后关闭。前三项是固定提示、按名称排序的工具 Schema、工作树根 `AGENTS.md`。其后是当前任务的历史消息和最新用户消息。`/status` 与 `/compact` 在本地执行。`/compact` 保留前缀和事件历史，后续请求从压缩标记之后重新构建，不生成语义摘要。
- **单次响应**：stdout 每行一个 JSON 对象。`{"type":"chunk","text":"…"}` 逐段转为 `message.delta`。允许至多一个 `{"type":"tool_call","name":"read_file","arguments":{"path":"README.md"}}`，最后必须发送 `{"type":"done","usage":{"input_tokens":12,"cached_input_tokens":9,"output_tokens":2}}` 并正常退出。Vela 校验和执行工具后追加 `assistant` 请求与 `tool` 结果，重新调用模型。最多 8 次工具调用，每次请求 1 MiB、响应 2 MiB、超时 120 秒。模型用量与本地估算分开，缓存量从总输入中扣除后记为新输入，不以估值覆盖实测值。
- **MCP**：通过任务弹窗添加模板、探针并记录服务 ID，在仓库 `.vela.local.yaml` 写入 `mcpServers: [mcp-实际编号]` 后重新确认配置信任。未启用时不暴露工具。内核用 `/mcp 服务ID 工具名 {JSON参数}` 发起，审批目标由服务 ID、工具和规范化参数组成，会话授权仅精确匹配。Serena 只开放符号检索，写入与 Shell 工具在 Vela 端拒绝。每次进程使用临时配置和项目外元数据目录。外部 ACP 的 `mcpServers` 保持为空，直到受控代理交付。ACP 本会话批准仅写入 Vela `session_grants`，重启清除，每次发给适配器的仍是 `allow_once`。
- **本地提交**：只支持已信任且停止执行、关闭终端的受管 `vela/task-<id>`。在 Diff 页选择「预览全部未提交变更」，临时索引生成相对 HEAD 的待提交快照。已有暂存内容、受保护文件或陈旧快照均拒绝。输入说明后确认，只更新任务分支，使用预览时的 HEAD 作为旧值校验，记录 `git.committed`。不改主分支，不推送。

## D4 · 回归与回退

先用隔离 `VELA_HOME`、临时 Git 仓库验证。沿用 `native.db`，首批桌面接入不修改 DDL。引入休眠等新语义前备份数据库并验证回退，禁止旧程序把休眠误判为归档。验收拆分为自动化、本机实测、未验证，性能与真实引擎不能用构建结果代替。具体采样见实施计划。
