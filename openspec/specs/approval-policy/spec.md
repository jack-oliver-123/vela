# approval-policy Specification

## Purpose
策略裁决与审批授权的边界：命中规则名与原因必须透传，全局禁令与会话授权物理分表。该能力覆盖四级矩阵、三选项审批与超时恢复，不允许静默拦截。
## Requirements
### Requirement: 裁决结果显式透传规则名与原因

Policy Evaluator 返回 `Ask` 或 `Deny` 时，系统 SHALL 同步发出带命中规则名与原因的事件并呈现给用户，不得静默拦截。

#### Scenario: 拒绝时可见规则名

- **WHEN** 某次工具调用被规则拒绝
- **THEN** 界面显示命中的规则名与拒绝原因，任务不停留在运行态

#### Scenario: 待审批时可见规则名

- **WHEN** 某次工具调用命中 `Ask` 档规则
- **THEN** 出现审批卡，卡上显示规则名与原因

### Requirement: L3 全局禁令优先且硬拒绝

全局 `operator_policies` 的 L3 规则 SHALL 优先于任何会话授权，命中时直接拒绝且不提供允许入口。

#### Scenario: 全局禁令不可被会话授权覆盖

- **WHEN** 会话此前已允许同类操作，而该操作命中 L3 全局禁令
- **THEN** 操作被硬拒绝，界面不提供「允许」按钮

### Requirement: 审批响应只写会话授权

系统 SHALL 把审批响应写入 `session_grants`，且 `operator_policies` 与 `session_grants` MUST 物理分表；审批响应不得修改全局策略。

#### Scenario: 允许一次不改变全局策略

- **WHEN** 用户在审批卡上选择允许
- **THEN** 仅当前会话获得该次授权，`operator_policies` 内容保持不变

### Requirement: 四级策略矩阵与三选项审批

Policy Evaluator SHALL 支持四级档位与规则矩阵，审批卡 MUST 提供三选项（允许一次、会话允许、拒绝）并在超时后回到安全默认。

#### Scenario: 会话允许只影响当前会话

- **WHEN** 用户在审批卡选择会话允许
- **THEN** 仅当前会话获得该类授权，全局策略条目数不变

#### Scenario: 审批超时

- **WHEN** 审批卡在超时时间内未被处理
- **THEN** 该次调用按拒绝处理，界面显示超时原因

### Requirement: 审计与日志轮转

系统 SHALL 记录行为审计，并对系统、ACP、Git 与验收日志做轮转，保留可追溯的决策链。

#### Scenario: 拒绝留痕

- **WHEN** 某次工具调用被拒绝
- **THEN** 审计记录包含规则名、原因与时间，日志文件按策略轮转

### Requirement: 内置审批绑定真实来源与当前轮次

系统 SHALL 由受信入口确定 `permission.decision.decidedBy`，MUST NOT 采信调用方自报来源。内核 `permission.request` SHALL 带真实 `turnId`、`callId` 与 `reqId=kernel-{callId}`，自动裁决沿用该请求标识。`external_chat_user` 仅预留。

#### Scenario: 区分用户入口

- **WHEN** 用户通过卡片按钮或卡片快捷键、内置聊天专用入口分别裁决
- **THEN** 前者记录 `user`，后者记录 `builtin_harness_user`；人工拒绝保留申请规则并记录原因 `用户拒绝`

#### Scenario: 策略压过授权与待审答复

- **WHEN** 同一目标匹配多条策略、已获会话授权，或等待期间新增全局 Deny 后用户点击允许
- **THEN** 按 Deny > Ask > Allow 优先，提交时重查；策略自动决定记 `operator_policy`，强拒使用实际规则与原因，不执行操作，不留下待审项

#### Scenario: 仅无策略的同会话同目标可复用

- **WHEN** 无策略且允许会话授权的请求被会话允许，随后再次申请
- **THEN** 仅同一会话相同目标可自动放行并记 `session_grant`；改变仓库、引擎、标题、读工具或读取范围重新裁决；允许一次不落授权，任何响应都不改全局策略

#### Scenario: 错误绑定不能消费请求

- **WHEN** 文字答复的任务、轮次或请求不匹配，审批已处理、任务空闲，或请求不属于内核工具
- **THEN** 返回 `审批已失效`，不取走其他待审项；不能靠伪造请求前缀或目标取得资格

### Requirement: 聊天文字仅答复手动编辑时绑定的卡片

系统 SHALL 仅对当前 `vela-builtin` 任务中具备非空轮次与调用标识的卡片启用文字审批。手动编辑后去除首尾空白的整句 MUST 精确匹配 `允许这一次`、`会话允许`、`拒绝`，分别对应 `allow_once`、`allow_session`、`deny`。

#### Scenario: 明确答复不是模型消息

- **WHEN** 用户输入有效指令并点击相应审批主操作或按 Enter
- **THEN** 仅提交一次绑定的答复，不发送提示、插话、排队或写入模型上下文；成功仅清除未再修改的草稿，失败保留草稿；停止仍可用，输入法组字与 Shift+Enter 不提交

#### Scenario: 普通文本与旧事件不授权

- **WHEN** 文本包含否定、引用或其他内容，或旧卡片缺少轮次或调用标识
- **THEN** 输入框保持普通发送语义，旧卡仅支持原 GUI 操作；专用接口收到非指令返回 `无效审批指令`，历史、队列、模型输出及消息角色不能触发授权

#### Scenario: 草稿和卡片变化

- **WHEN** 已绑定文字后切卡、切任务或程序附加草稿
- **THEN** 旧文字不得自动绑定新请求；提交过期答复提示 `审批已失效`，不审批也不排队

#### Scenario: 显式 Ask 禁止会话授权

- **WHEN** 用户对显式 Ask 或不支持会话授权的卡片输入 `会话允许`
- **THEN** 提示 `此操作不允许会话授权`，不排队、不写授权，保留待审项

### Requirement: 内核审批限时且只有一个胜者

系统 SHALL 在等待 300 秒仍未处理时按拒绝裁决。点击、文字、停止与超时 MUST 竞争同一待审项，过期工作不得复活。

#### Scenario: 超时拒绝

- **WHEN** 内核申请等待到期且无更高优先级禁令
- **THEN** 唯一决定来源为 `timeout`，记录申请规则及 `审批超时`，不执行操作，移除待审项并显示原因

#### Scenario: 竞争与停止

- **WHEN** 用户答复与超时并发，或停止先撤销待审请求
- **THEN** 只采用先提交的一次决定；停止先赢时不执行副作用，迟到答复不改变结果，任务不悬挂


### Requirement: 同任务多条待审批逐条可见可处理

同一任务同时存在多条待审批时，系统 SHALL 按到达顺序逐条呈现每条审批卡，MUST NOT 让后到者覆盖先到者。决定 SHALL 只清除对应 `reqId` 的待审批，其余保留；重复 `reqId` 的请求 MUST NOT 重复入队。文字审批仅在唯一一张合格卡时可用，多条待审批时整句指令 MUST NOT 盲批任意一张，须在卡片上逐条处理。

#### Scenario: 第二条到达后第一条仍可处理

- **WHEN** 同一任务先后收到两条 `permission.request`
- **THEN** 两张审批卡按到达顺序同时可见，各自可批准或拒绝

#### Scenario: 决定只清对应请求

- **WHEN** 用户先决定后到的待审批
- **THEN** 仅该 `reqId` 的卡消失，先到的卡保留且仍可处理

#### Scenario: 多卡时文字指令不盲批

- **WHEN** 同一任务有多条合格待审批，用户在输入框输入整句审批指令
- **THEN** 不提交任何决定并提示逐条处理，指令不作为普通消息发送

### Requirement: 设置页策略列表与后端一致

设置页全局策略列表 SHALL 绑定当前环境并以最新读取结果为准：删除成功后界面 MUST 立即移除该策略并重新读取校验；环境切换后旧环境的迟到响应 MUST NOT 覆盖新环境列表；加载失败 MUST 显示失败与重新加载入口，且 MUST NOT 同时显示「还没有全局策略」。

#### Scenario: 删除策略后列表刷新

- **WHEN** 用户在设置页删除一条全局策略且后端确认成功
- **THEN** 该策略立即从列表消失，界面重新读取列表校验，重复点击已删除策略不再可能

#### Scenario: 环境切换时迟到响应被丢弃

- **WHEN** 策略列表加载期间切换环境，旧环境响应随后才返回
- **THEN** 界面只显示新环境的策略列表，旧环境策略不冒充当前审批边界

#### Scenario: 加载失败不显示空列表

- **WHEN** 策略列表首次加载或刷新失败
- **THEN** 界面显示刷新失败与重新加载入口，保留上次已知列表（如有），不显示「还没有全局策略」

### Requirement: 内容型审批展示内容且会话授权绑定内容

`write_file` 与 MCP `prompt_send` 的审批 SHALL 向用户展示待批准内容的预览（可截断）、字节数与 SHA-256；预览只驻内存并经桌面命令提供，事件与待审查询只记哈希、大小等元数据，未批准内容 MUST NOT 落入事件库。`write_file` 的会话授权 SHALL 绑定内容哈希，同路径换内容 MUST 重新审批；敏感路径（`AGENTS.md`、`CLAUDE.md`、`.vela.yaml`、`.vela/`、`.github/` 下文件）与 `prompt_send` MUST NOT 提供会话授权，旧版按裸目标落的授权 MUST NOT 让其免审。用户显式配置的全局 Allow 策略仍按策略放行。

#### Scenario: 同路径换内容重新审批

- **WHEN** 用户对某路径某份内容选择会话允许，随后同路径写入不同内容
- **THEN** 再次出现审批卡并展示新内容预览，不自动放行

#### Scenario: 敏感路径与外部指令每次确认

- **WHEN** 写入 `AGENTS.md`、`.vela/hooks/*`、`.github/workflows/*`，或外部工具再次 `prompt_send`
- **THEN** 审批卡不提供会话允许，尝试会话授权被拒绝且待审项保留

### Requirement: 策略 pattern 语法明确且不被通配放大

全局策略 pattern SHALL 以 `*` 匹配任意长度字符、`?` 匹配单个字符、`\` 转义下一个字符为字面量；其余字符（含 `%`、`_`）MUST 按字面量匹配且大小写敏感，不得使用 SQL `LIKE` 的通配与大小写不敏感语义。设置页 MUST 提示该语法。旧版按 LIKE 语义落库的 pattern（`%`/`_` 通配）在启动时 MUST 一次性迁移到新语法并保留原命中范围，已有 Deny MUST NOT 因升级静默失效；旧版按界面提示写下的 `*` pattern 迁移后 SHALL 作为通配生效。

#### Scenario: 星号 Deny 生效

- **WHEN** 用户设置 Deny pattern `mcp:prompt_send:*`，外部工具对任意任务调用 `prompt_send`
- **THEN** 命中 Deny 并透传规则名与原因

#### Scenario: 精确 Allow 不被放大

- **WHEN** 用户设置 Allow pattern `edit:notes_1%`，随后请求目标为 `edit:notesA1xyz` 或大小写不同的目标
- **THEN** 不命中该 Allow，按默认审批裁决

#### Scenario: 旧版 pattern 迁移保留命中范围

- **WHEN** 数据库中存在旧版 Deny pattern `kernel:vela_create:%` 并启动新版
- **THEN** pattern 按 LIKE 语义迁移为 `kernel:vela?create:*` 且仍拦截建任务，列表中显示新语法
