# builtin-kernel-tools Specification

## Purpose
TBD - created by archiving change v0-1-1007-builtin-kernel-tools. Update Purpose after archive.
## Requirements
### Requirement: 内置内核的 Vela 自身查询工具

内置自研内核（`vela-builtin`）SHALL 提供 `vela_tasks`、`vela_task`、`vela_events`、`vela_diff`、`vela_approvals` 五个只读工具，返回值 MUST 来自归一化事件（`events.seq`）与真实 Git Worktree，MUST NOT 暴露 ACP 原始报文。除明确指定当前任务的单任务查询外，系统 MUST 在读取前裁决。

#### Scenario: 查询任务列表

- **WHEN** 模型调用 `vela_tasks` 且获准
- **THEN** 返回全部受管任务摘要，默认不含绝对路径；传 `includePaths: true` 时才包含路径；默认或 false 使用 `kernel:vela_tasks:summary`，true 使用 `kernel:vela_tasks:paths`，两者不能共用授权

#### Scenario: 分页查询事件

- **WHEN** 模型在允许的范围内调用 `vela_events` 并传入 `cursor`
- **THEN** 返回 `seq > cursor` 的事件，条数不超过 `limit`（默认 200、上限 500），并返回 `nextCursor`

#### Scenario: Diff 超限截断

- **WHEN** 允许读取的 `vela_diff` 输出超过 256 KiB
- **THEN** 返回前 256 KiB 并标记 `truncated: true`，不静默截断

#### Scenario: 待审审批来自事件推导

- **WHEN** 模型在允许的范围内调用 `vela_approvals`
- **THEN** 只返回「有 `permission.request` 且无对应 `permission.decision`」的待审项，不返回已决或超时项

#### Scenario: 单任务与全局范围

- **WHEN** `vela_task`、`vela_events`、`vela_diff` 或 `vela_approvals` 指定非空任务
- **THEN** 当前任务直读，其他任务按 `kernel:{name}:task:{task}` 裁决；仅 `vela_approvals` 省略 task 时按 `kernel:vela_approvals:all` 裁决

#### Scenario: 非法参数不扩大读取范围

- **WHEN** 必填 task 缺失、task 为空或类型错误、includePaths 非布尔，或分页参数非法
- **THEN** 在申请和读取前返回参数错误，不降级到全局查询

### Requirement: 内置内核的建任务工具

内置自研内核 SHALL 提供 `vela_create` 工具，严格校验参数后按 `kernel:vela_create:` 加紧凑 JSON 数组 `[repo,engine,title]` 逐次裁决，仅获准后以相同参数直调 `Core::create_with_engine` 创建受管任务，MUST NOT 限制单 turn 建任务数量，MUST NOT 自动派发指令。

#### Scenario: 引擎未探针时失败

- **WHEN** 模型调用 `vela_create` 获准但目标引擎状态不是 `verified`
- **THEN** 工具返回包含引擎状态与原因的明确错误，不创建 Worktree

#### Scenario: 连续创建不受数量限制

- **WHEN** 模型在同一 turn 内多次调用 `vela_create`
- **THEN** 每次调用独立裁决，获准后独立执行，不计入其他工具的 8 次上限；槽位或端口耗尽时返回 `allocate` 的明确错误，不静默失败

#### Scenario: 未获准前无副作用

- **WHEN** 默认询问等待中、策略或用户拒绝、超时或停止先赢
- **THEN** 不新增任务、分支或 Worktree；有效批准只创建一次，成功结果含新任务 ID、仓库和引擎；GUI 手动创建不经过内核门禁

#### Scenario: 创建卡片可核对

- **WHEN** 创建参数省略仓库或引擎，或标题含分隔符与引号
- **THEN** 以当前仓库和内置引擎补齐缺省值，卡片展示解码后的标题、仓库和引擎；旧格式或解析失败显示原目标，不改授权键

### Requirement: 不开放的高危动作

内置内核 MUST NOT 提供修改安全边界的工具，包括 `trust`、`set_policy`、`add_engine`、`add_mcp`、`register`，也 MUST NOT 提供终端交互工具与 `archive` / `sleep` / `wake`。

#### Scenario: 高危工具不存在

- **WHEN** 模型尝试调用 `vela_trust` 或 `vela_set_policy`
- **THEN** 返回未知工具错误，不执行任何副作用

### Requirement: 工具调用事件留痕

每次内置工具调用 SHALL 写 `tool.call` 与 `tool.result` 归一化事件，MUST NOT 新增事件类型。

#### Scenario: 工具调用可追溯

- **WHEN** 模型调用任一 `vela_*` 工具
- **THEN** 事件流中出现对应的 `tool.call` 与 `tool.result`，后者含状态与耗时

### Requirement: 注册表驱动分发前裁决

系统 SHALL 以同一注册条目的 risk、scope、handler 和实际参数决定门禁，取代 1009 的仅标记行为，MUST NOT 改变模型 Schema 或稳定前缀字节。

#### Scenario: 工作树文件访问

- **WHEN** 调用 `read_file`、`glob`、`grep` 或 `write_file`
- **THEN** 前三者在路径边界内直读；写入先验证内容和安全路径，反斜线转 `/` 后按 `kernel:write_file:{path}` 裁决一次，审批卡展示内容预览与哈希、会话授权绑定内容哈希（敏感路径不提供会话授权，见 approval-policy），获准后复核轮次、目录和路径才写入

#### Scenario: 外部调用不重复审批

- **WHEN** 调用 `mcp_call`
- **THEN** 仅走原 MCP 信任、摘要、参数校验与单次审批，不附加内核审批

#### Scenario: 未定义权限与自审批失败

- **WHEN** 已注册工具的权限组合未知，或模型尝试 `decide`、`vela_decide`、`approval_decide`
- **THEN** 前者报 `未定义工具权限：{name}`，后者按未知工具拒绝，不产生授权或执行副作用

### Requirement: 内核调用失败可关联且可恢复

系统 SHALL 在 `tool.call` 与 `tool.result` 记录同一真实 `turnId` 和 `callId`，包括校验失败与审批失败；结果 MUST 包含状态和耗时。

#### Scenario: 拒绝可重放

- **WHEN** 策略、人工或超时拒绝内核申请
- **THEN** 仅写一次 `failed` 结果，`outputPreview` 与中断原因包含 `审批拒绝：{rule} · {reason}`，取自已提交裁决；任务回到 `READY_FOR_REVIEW`，重放可见规则与原因，不重复插入裁决消息

#### Scenario: 停止撤销待审调用

- **WHEN** 用户在待审期间停止任务
- **THEN** 撤销与该调用唯一的失败结果一起提交，旧轮次不重复写结果，任务不留在运行态


### Requirement: 仓库配置与钩子原文不对模型暴露

内置内核文件工具与 Serena 只读检索的路径校验 MUST 拒绝读取 `.vela.yaml`、`.vela.yml` 与 `.vela/` 目录下任意文件（含嵌套子目录与大小写变体），`glob`/`grep` 扫描 MUST 跳过这些路径，与 `/hooks` 不回显钩子命令的边界一致。写入这些路径不因此被硬禁，仍按敏感路径逐次审批（见 approval-policy）。

#### Scenario: 模型尝试读取配置或钩子

- **WHEN** 模型以 `read_file` 读取 `.vela.yaml` 或 `.vela/hooks/` 下文件，或以 `glob`/`grep` 扫描工作树
- **THEN** 读取被拒绝且不返回内容，扫描结果不包含这些路径与命中

### Requirement: Diff 不带出受保护与仓库配置内容

任务 Diff（桌面端与 `vela_diff` 共用同一生成路径）MUST 排除受保护文件与仓库配置/钩子路径（`.vela.yaml`、`.vela.yml`、`.vela/`）的变更内容，只注明被隐藏的文件名；受保护文件改名到无害名称时，改名前后两侧 MUST 一并隐藏。普通文件变更照常呈现。

#### Scenario: Diff 含凭据文件变更

- **WHEN** 变更包含未跟踪的 `.env` 与普通文件修改并请求 Diff
- **THEN** Diff 只含普通文件内容与被隐藏文件名说明，不含 `.env` 内容

### Requirement: 受保护路径名单覆盖常见凭据与备份变体

受保护路径判定（模型文件工具、Diff、Checkpoint、审查共用）MUST 覆盖常见凭据目录（`.kube`、`.gnupg`、`.docker`、`.azure`、`.claude` 等）与文件（`.netrc`、`.git-credentials`、`.pypirc`、`.pgpass`、裸 `credentials`、`id_ecdsa`/`id_dsa`、`*.pfx`/`*.p12`/`*.keystore` 等），并 MUST 按词干与备份后缀变体匹配：`credentials.*`/`credentials-*`、SSH 私钥词干变体、以及 `.bak`/`.old`/`.txt`/`~`/编号等备份后缀叠加的变体（如 `credentials.json.bak`、`id_rsa.txt`）与原名同等受保护，大小写不敏感。

#### Scenario: 模型尝试读取凭据备份变体

- **WHEN** 模型以 `read_file` 读取 `credentials.json.bak` 或 `.kube/config`，或以 `glob`/`grep` 扫描含此类文件的工作树
- **THEN** 读取被拒绝且不返回内容，扫描结果不包含这些路径与命中

### Requirement: 文件扫描预算、取消与特殊文件拒绝

`glob` / `grep` 扫描 MUST 有界：已见条目数、已读字节数与扫描时长均有预算，任一耗尽 MUST 停止扫描并以 `truncated: true` 返回已收集结果，MUST NOT 无界全树遍历或全量收集后才截断；结果收集 MUST 有界，输出仍为排序后的前 1000 条，恰好 1000 条不算截断。扫描 MUST 定期检查本轮取消信号，取消后 MUST 及时报错终止，MUST NOT 挂死到工具超时。单个条目或子目录出错 MUST 跳过并在结果 `skipped` 中计数（结果不完整时 `truncated: true`），MUST NOT 让整次扫描失败；根目录本身不可读仍报错。`read_file`、`grep` 与仓库 `AGENTS.md` 读取 MUST 只读普通文件：FIFO、设备、套接字等特殊文件 MUST 在读取前拒绝或跳过，MUST NOT 打开阻塞等待（FIFO 长度为 0，只查长度不构成校验）；单文件读取 MUST 封顶，读取中变大也不能无界读入。

#### Scenario: 大仓库扫描超预算

- **WHEN** 工作树条目数、待读字节或扫描时长超过预算
- **THEN** 扫描停止并返回已收集的排序结果，`truncated: true`，工具调用在预算内结束

#### Scenario: 工作区含 FIFO

- **WHEN** 模型以 `read_file` 读取 FIFO，或 `grep` 扫描含 FIFO 的工作树，或仓库 `AGENTS.md` 是 FIFO
- **THEN** `read_file` 与 `AGENTS.md` 读取立即报错拒绝，`grep` 跳过该条目并计入 `skipped`，三者都不阻塞等待写入端

#### Scenario: 扫描中取消或条目出错

- **WHEN** 用户在 `glob` / `grep` 扫描中停止任务，或扫描中某个条目/子目录读取出错
- **THEN** 取消使扫描及时报错终止；条目出错只跳过该条目并计入 `skipped`，其余结果照常返回
