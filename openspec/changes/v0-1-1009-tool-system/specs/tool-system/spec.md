## ADDED Requirements

### Requirement: 工具注册表单一入口

自研内核 SHALL 以单一注册表作为全部内置工具的唯一入口：每个工具的声明（`name`、description、inputSchema、`risk`、`scope`）与其分发处理 MUST 在同一处注册；模型可见的工具清单（`tools()` / `tools_for()`）与 `Turn::tool` 的分发 MUST 都从该注册表派生，MUST NOT 再有第二处硬编码清单或按名字维护的分发分支与之并行。新增工具 MUST 只需在注册表增加一个条目，声明与分发即同时生效。重名注册 MUST 响亮失败（报错或测试期断言），MUST NOT 静默覆盖、自动加前缀或后写者胜。未注册的工具名 MUST NOT 出现在模型清单中，被调用时 MUST 返回未知工具错误且无副作用。

#### Scenario: 声明与分发自动一致

- **WHEN** 枚举注册表全部条目并与模型可见工具清单逐一比对
- **THEN** 两者名称集合完全相同，每个条目都有 name、description、inputSchema、`risk` 与 `scope`，且每个已声明工具都能被分发到其处理逻辑，无「声明了调不动」或「能调没声明」的条目

#### Scenario: 重名注册被拒绝

- **WHEN** 向注册表注册一个与既有条目同名的工具
- **THEN** 注册响亮失败并指出冲突名称，原条目不被覆盖

#### Scenario: 未注册工具不可调用

- **WHEN** 模型调用一个未注册的工具名（如 `vela_trust` 或任意虚构名称）
- **THEN** 返回未知工具错误，不执行任何副作用，且该名称不出现在模型可见清单中

#### Scenario: mcp_call 条件注册

- **WHEN** 仓库未受信任，或受信任但未启用任何 MCP 服务器
- **THEN** 模型清单不含 `mcp_call`
- **AND WHEN** 仓库受信任且启用了至少一个 MCP 服务器
- **THEN** `mcp_call` 经同一注册入口出现，其 Schema 的服务器枚举为已启用服务器的确定性排序列表

### Requirement: 工具分级标记 risk 与 scope

每个注册条目 SHALL 带 `risk`（`read` / `write`）与 `scope`（`workspace` / `vela` / `external`）两个标记，取值 MUST 与下表逐一一致。`risk=read` 表示该工具不改变任何状态；`risk=write` 表示可能改变状态，含无法证明只读的外部调用（`mcp_call` 的目标工具副作用不可知，按 `write` 保守标记）。`scope` 表示作用域：`workspace` 为任务工作树内文件，`vela` 为 Vela 自身的任务与事件状态，`external` 为 Vela 之外的外部服务。标记 MUST 仅作结构化描述：本版 MUST NOT 据此拦截、放行、要求审批或改变任何工具的执行结果；既有 `write_file` 审批与 `mcp_call` 授权校验 MUST 保持原行为。标记为内部元数据，MUST NOT 进入模型可见的工具 Schema 或 `context_prefix`。

| 工具 | risk | scope | 依据 |
| :--- | :--- | :--- | :--- |
| `read_file` | `read` | `workspace` | 只读工作树内文本 |
| `glob` | `read` | `workspace` | 只列工作树内文件名 |
| `grep` | `read` | `workspace` | 只搜工作树内文本 |
| `write_file` | `write` | `workspace` | 写工作树内文件（既有审批不变） |
| `vela_tasks` | `read` | `vela` | 只读任务摘要 |
| `vela_task` | `read` | `vela` | 只读任务详情 |
| `vela_events` | `read` | `vela` | 只读归一化事件 |
| `vela_diff` | `read` | `vela` | 只读任务的 Git 差异 |
| `vela_approvals` | `read` | `vela` | 只读待审请求 |
| `vela_create` | `write` | `vela` | 创建受管任务与工作树 |
| `mcp_call` | `write` | `external` | 外部 MCP 工具副作用不可知，保守按写标记 |

#### Scenario: 标记表逐项可测

- **WHEN** 自动化测试枚举注册表并读取每个条目的 `risk` 与 `scope`
- **THEN** 11 个工具的标记与上表逐一相等，无缺项、无多项

#### Scenario: 标记不产生门禁

- **WHEN** 模型调用 `risk=write` 的 `vela_create` 或 `risk=read` 的任一工具
- **THEN** 执行路径与本版之前一致：不因标记新增审批、拦截或放行；`write_file` 仍走既有审批，`mcp_call` 仍走既有授权校验

#### Scenario: 标记不进模型上下文

- **WHEN** 构造模型可见工具 Schema 并序列化
- **THEN** Schema 中不含 `risk` / `scope` 字段，`context_prefix` 字节内容不因标记引入而改变

### Requirement: Append-Only 稳定前缀与逐字节确定性

注册表改造后，自研内核 SHALL 继续以 `System Prompt → 固定排序工具 Schema → 仓库 AGENTS.md` 组成 Append-Only 稳定前缀。工具 Schema MUST 按工具名确定性排序，嵌套枚举列表（含 `mcp_call` 的服务器列表）MUST 排序后序列化；注册顺序、配置顺序或 `HashMap` 迭代顺序 MUST NOT 影响序列化结果。动态时间、任务状态等动态上下文 MUST 仅经 `append_dynamic` 追加在最新 `user` 消息尾部，MUST NOT 写入稳定前缀或落库的用户原文。

#### Scenario: 连续两次 context_prefix 逐字节相同

- **WHEN** 同一仓库、同一工具集下连续两次构造 `context_prefix` 并序列化为字节
- **THEN** 两次字节逐字节完全相同

#### Scenario: 注册与配置顺序不影响前缀

- **WHEN** 以不同注册顺序构建注册表、或 MCP 服务器以不同配置顺序启用，再构造 `context_prefix`
- **THEN** 工具 Schema 段字节与标准顺序构造的结果逐字节相同

#### Scenario: 动态上下文不污染前缀

- **WHEN** 连续多轮 turn 发送带动态时间与任务态的请求
- **THEN** 每轮 `context_prefix` 逐字节不变，动态上下文只出现在发给模型的最新 `user` 消息尾部，落库的用户 `message.delta` 保持原文

### Requirement: 内置命令注册表与四个新命令

内置命令 SHALL 经单一命令注册表分发：每个命令的名称、说明与处理 MUST 在同一处注册，既有 `/status` `/compact` `/mcp` 的语义 MUST 保持不变。新增 `/skills` `/hooks` `/agents` `/memory` 四个命令，分别报告各自能力与状态：`/skills` 报告已装载 Skill（Skill 系统归 1011，本版无装载机制时如实报告为空）；`/hooks` 列出已配置的钩子（如任务级 `PreTaskExec` / `PostTaskExec`），只列不执行；`/agents` 列出已注册引擎 / Agent 及其状态；`/memory` 报告双层记忆的条目概况（计数与位置），MUST NOT 把记忆全文倾倒进回复。无配置时每个命令 MUST 显示明确空态：一句可读的「当前为空 / 未配置」类说明，不报错、不返回空白、不堆解释性文字、不虚构条目。未知斜杠命令 MUST NOT 被命令注册表吞掉，仍按普通用户输入处理。

#### Scenario: 四个命令无配置时明确空态

- **WHEN** 在无已装载 Skill、无已配置钩子、无外部 Agent、记忆为空的状态下分别执行 `/skills` `/hooks` `/agents` `/memory`
- **THEN** 每个命令都返回明确的空态说明（指出该项当前为空或未配置），不报错、不空白、不列出任何虚构条目

#### Scenario: 有配置时如实列出

- **WHEN** 仓库配置了任务级钩子、存在已注册引擎、或记忆中已有条目时执行对应命令
- **THEN** `/hooks` 列出钩子名称、`/agents` 列出引擎与状态、`/memory` 给出条目计数与位置概况，且 `/memory` 不输出记忆全文，`/hooks` 不触发任何钩子执行

#### Scenario: 既有命令语义不变

- **WHEN** 执行 `/status`、`/compact` 或 `/mcp`（含 `/mcp 服务ID 工具名 JSON` 形式）
- **THEN** 行为与注册表改造前一致：`/status` 给出引擎、工具数与用量摘要，`/compact` 写入手动压缩事件，`/mcp` 列出或调用已启用服务器

#### Scenario: 未知命令不被吞掉

- **WHEN** 用户输入未注册的斜杠命令（如 `/unknown`）
- **THEN** 它不被当作内置命令执行，而是按普通输入进入既有处理路径

### Requirement: tool.result 截断标记与耗时分位数

每次工具调用 SHALL 继续写成对的 `tool.call` 与 `tool.result` 归一化事件，MUST NOT 新增事件 kind。`tool.result` payload MUST 含 `truncated` 布尔字段：当工具结果被其自身上限截断时为 `true`（含 `vela_diff` 超过 256 KiB、`read_file` 超过字符上限、`glob` / `grep` 命中超过条目上限等既有上限），未截断时为 `false`；恰好达到上限不算截断。截断 MUST NOT 静默发生——结果内容本身的既有截断标记（如 `vela_diff` 返回值内的 `truncated`）保持不变，事件级标记与之一致。`tool.result` MUST 继续含 `durationMs`；系统 SHALL 基于已落库 `tool.result` 的 `durationMs` 提供分位数统计（样本计数、p50、p95、最大值），并在 `/status` 输出中可查。分位数 MUST 以确定性方法计算（如最近秩法），同一组样本结果可复现；无样本时 MUST 明确表示无数据（如计数为 0 且分位为空），MUST NOT 用 0 冒充分位数。历史事件缺少 `truncated` 字段时，消费方 MUST 容忍并按未知处理，MUST NOT 因此报错或回填改写历史事件。

#### Scenario: 截断结果带标记

- **WHEN** 工具结果超过其上限（如 `vela_diff` 输出超过 256 KiB）
- **THEN** 对应 `tool.result` 的 `truncated` 为 `true`，且返回值内的既有截断标记一致为真

#### Scenario: 未截断与恰达上限不误报

- **WHEN** 工具结果未超过上限，或恰好等于上限
- **THEN** 对应 `tool.result` 的 `truncated` 为 `false`

#### Scenario: 分位数可复现

- **WHEN** 已落库一组已知 `durationMs` 的 `tool.result` 后查询分位数统计或执行 `/status`
- **THEN** 返回的计数、p50、p95 与最大值与按确定性方法手算的结果一致，重复查询结果不变

#### Scenario: 无样本明确无数据

- **WHEN** 当前任务尚无任何 `tool.result` 时查询分位数统计
- **THEN** 计数为 0 且分位明确为空，不输出伪造的 0 分位数

#### Scenario: 历史事件兼容

- **WHEN** 读取本版之前写入、无 `truncated` 字段的 `tool.result` 事件
- **THEN** 读取与统计不报错，该字段按未知处理，历史事件不被改写

### Requirement: vela_* 纳入注册表与 vela_create 不限量可观测

6 个 `vela_*` 工具 SHALL 全部经统一注册表声明与分发，行为口径与 1007 轨道 I 一致（只读五件套的数据来源、分页与截断语义不变）。`vela_create` SHALL NOT 限制单 turn 建任务数量：它 MUST NOT 计入单 turn 有界工具调用上限，每次调用独立执行，MUST NOT 自动派发指令。其行为 MUST 可观测：每次调用写成对的 `tool.call` / `tool.result`（以 `callId` 对应），成功时 `tool.result` 状态为完成且结果含新建任务 ID（及仓库、引擎），调用次数可由事件流计数得出；失败时（如目标引擎未验证、槽位或端口耗尽）`tool.result` 状态为失败并含明确原因，MUST NOT 静默失败或部分创建后不留痕。

#### Scenario: 同一 turn 多次创建不受数量限制

- **WHEN** 模型在同一 turn 内多次调用 `vela_create`，次数超过其他工具的单 turn 上限
- **THEN** 每次调用独立执行、不因数量被拒绝，每次都有成对的 `tool.call` / `tool.result`，成功结果含各自新建的任务 ID，且不自动派发指令

#### Scenario: 创建失败显式留痕

- **WHEN** `vela_create` 因引擎未验证或槽位 / 端口耗尽而失败
- **THEN** `tool.result` 状态为失败并给出明确原因，不创建工作树，不静默吞掉错误

#### Scenario: 只读五件套口径不变

- **WHEN** 经注册表调用 `vela_tasks`、`vela_task`、`vela_events`、`vela_diff`、`vela_approvals`
- **THEN** 返回口径与 1007 轨道 I 一致：默认不含绝对路径、事件分页带 `nextCursor`、Diff 超 256 KiB 标记截断、待审项由事件推导
