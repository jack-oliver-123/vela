# native-desktop-shell Specification

## Purpose
Tauri 2 + React 桌面壳的界面、IPC 与打包契约。

## Requirements

### Requirement: 原生五态界面

桌面端 SHALL 以 Tauri 2 外壳承载 React + TypeScript 界面，继续提供首页、会话、Agents 总览、专注 Diff 与 Verify 五类主工作视图，并支持中文输入与中文回复；视觉与交互 MUST 遵守 `DESIGN.md` 的单侧栏、无边框内联折叠与克制动效约定。

#### Scenario: 五个界面均可打开

- **WHEN** 启动桌面程序并切换侧栏中的首页、会话、Agents、Diff 与 Verify 入口
- **THEN** 五个视图都能打开，中文输入与新回复正常显示

### Requirement: 不依赖 Web 运行时

发布包 SHALL 使用 Windows 系统 WebView2 作为 Tauri 2 界面运行时，MUST NOT 携带或依赖 Node.js 运行时；`vela-native.exe`、`vela-mcp.exe` 与 `vela-wsl` 继续由发布包提供，审批、路径校验、Job Object、WSL 桥接与 Git 操作 MUST 留在 `crates/vela-core` 与 `crates/vela-native` 中。

#### Scenario: 检查运行依赖

- **WHEN** 对发布包执行依赖检查
- **THEN** 包内不包含 Node.js 运行时，桌面进程使用系统 WebView2，核心附属程序齐全，`vela-native.exe doctor` 可独立运行

### Requirement: Tauri IPC 只消费核心归一化状态

React 界面 SHALL 通过 Tauri 命令读取 `crates/vela-core` 的仓库、任务、引擎、MCP、事件与审批状态，并通过 `events.seq` 增量重放构建转录；界面 MUST NOT 解析 ACP 原始报文，MUST NOT 直接执行文件系统或 Shell 操作。

#### Scenario: 转录由归一化事件重建

- **WHEN** 用户选中一个已有任务并刷新界面
- **THEN** 界面按 `events.seq` 重新拉取事件并重建用户消息、Agent 回复、工具调用与挂起审批，不依赖任何 ACP 原始报文

#### Scenario: 审批操作走核心裁决

- **WHEN** 用户在审批卡上点击允许或拒绝
- **THEN** 界面只调用核心 `decide` 命令，审批结果、全局策略与会话授权由 `vela-core` 处理

### Requirement: 桌面系统集成

Tauri 桌面 SHALL 提供单实例、托盘图标、关闭隐藏到托盘、托盘恢复窗口与退出入口；窗口隐藏后核心任务 MUST 继续运行，用户从托盘恢复时 MUST 回到同一进程与同一任务上下文。托盘是可选的系统集成：图标缺失或托盘创建失败时 MUST NOT 阻止主窗口可用的应用启动，SHALL 降级为无托盘运行并向用户提示、把原因写入日志；无托盘时关闭窗口 SHALL 直接退出，MUST NOT 把窗口隐藏成既无恢复入口也无退出入口的后台进程。

#### Scenario: 关闭窗口后从托盘恢复

- **WHEN** 用户在窗口可见时点击关闭，然后从托盘菜单选择打开 Vela
- **THEN** 窗口恢复显示，任务列表、选中的任务与未完成审批保持原状，核心进程未重启

#### Scenario: 托盘创建失败时降级运行

- **WHEN** 启动时图标缺失或托盘创建失败
- **THEN** 应用继续启动并提示本次无托盘、关窗将直接退出，原因写入日志；用户关闭窗口时进程退出，不留下隐藏的后台进程

### Requirement: 前端构建与便携交付

桌面发布 SHALL 先构建 `apps/web` 产物并嵌入 Tauri 应用；便携包 MUST 包含桌面可执行文件、`vela-native.exe`、`vela-mcp.exe` 与 `vela-wsl`，且继续支持 `--doctor-json` 等无界面诊断入口。

#### Scenario: 便携包诊断入口可用

- **WHEN** 在隔离的 `VELA_HOME` 下运行便携包中的 `Vela.exe --doctor-json`
- **THEN** 输出包含 Windows、凭据存储、Job Object、WSL 核心与 ACP/MCP 状态的 JSON，进程不启动主窗口

### Requirement: 操作结果与状态刷新结果分离

桌面操作成功但随后快照刷新失败或未确认时，界面 SHALL 保留“操作已完成，但状态刷新失败”提示，MUST NOT 将其清空为无错误状态，并 SHALL 提供仅重新刷新、不重发原操作的入口；后续刷新成功后该提示 SHALL 清除。

#### Scenario: 操作成功但刷新失败

- **WHEN** 桌面操作已成功，但随后的状态快照刷新失败
- **THEN** 界面保留操作已完成但刷新失败的提示，并提供仅重新刷新入口

#### Scenario: 仅重试刷新

- **WHEN** 用户选择仅重新刷新
- **THEN** 界面只重读状态快照、不重发原操作，刷新成功后提示清除

### Requirement: 桌面操作防重入与审批决定锁定

桌面操作（审批决定、停止、归档、发送等经统一操作通道发出的动作）SHALL 同一时刻只允许一个在飞：并发调用 MUST 被同步拒绝而非排队或重发，先结束的操作 MUST NOT 提前解除仍在飞操作的忙碌状态。审批卡、停止与归档入口在操作进行中 SHALL 禁用。审批决定发出后 SHALL 按 request 本地锁定：决定成功后即使快照刷新未确认、旧审批卡仍在界面上，MUST NOT 对同一 request 再发第二次决定；决定失败或调用被拒时 SHALL 解锁，允许用户重试。

#### Scenario: 连点或先允许再拒绝

- **WHEN** 用户快速连点审批按钮，或先点允许再点拒绝
- **THEN** 只发出一次审批决定，第二次点击被锁定拒绝，后端不会收到两个互相矛盾的决定

#### Scenario: 操作进行中并发停止或归档

- **WHEN** 一个桌面操作尚未完成，用户点击停止或归档
- **THEN** 停止与归档入口处于禁用状态，并发调用被拒绝，界面在当前操作完成前保持忙碌

#### Scenario: 决定成功但刷新未确认

- **WHEN** 审批决定已成功，但随后快照刷新失败，旧审批卡仍显示
- **THEN** 该审批卡保持锁定，不能对同一 request 重复决定

#### Scenario: 决定失败可重试

- **WHEN** 审批决定调用失败
- **THEN** 该 request 解锁，用户可以重新作出决定

### Requirement: 状态快照同属一个环境代次

桌面状态刷新 SHALL 通过单次快照读取环境信息与仓库、任务、引擎、MCP 列表，整份快照 MUST 来自同一次原子捕获的当前环境（本地或某个 WSL 发行版）；环境切换 SHALL 原子替换环境名与 endpoint 并递增代次，环境信息 SHALL 携带该代次。切换发生在快照查询期间时，整份快照 MUST 仍属于捕获时的环境，MUST NOT 拼出环境名与数据来自不同环境的混合快照。

#### Scenario: 切换瞬间触发刷新

- **WHEN** 用户在本地与 WSL 之间切换环境的瞬间，轮询或 watcher 触发状态刷新
- **THEN** 界面提交的快照中环境名、代次与仓库/任务/引擎/MCP 列表同属一个环境，不出现跨环境混合数据

#### Scenario: 快照查询期间完成切换

- **WHEN** 一次快照查询尚未返回时环境切换完成
- **THEN** 该快照整体属于切换前的环境并被更新的刷新取代，界面最终显示切换后环境的完整快照

### Requirement: revision 轮询断连可见且恢复后清除旧错误

桌面界面 SHALL 监测 revision 轮询结果：连续失败达到阈值时 SHALL 将状态置为不可用并提示连接中断、数据可能过期，MUST NOT 静默保持旧的可用状态与旧数据；单次失败的抖动 MUST NOT 打扰用户。轮询在失败后首次成功时 SHALL 立即刷新快照确认恢复，即使 revision 未变化。快照刷新成功后 SHALL 清除此前由刷新失败产生的错误提示，MUST NOT 误清其他来源的错误。实时变更监听注册失败 SHALL 提示并退回轮询更新，组件卸载时 MUST NOT 泄漏监听。revision 轮询 SHALL 单飞：同一时刻至多一个 revision 请求在途，上一次请求未返回时 SHALL 跳过本轮轮询，MUST NOT 在慢操作或读超时期间持续发出请求在后端堆积、挤占用户命令；请求成功或失败结算后，下一轮轮询 SHALL 恢复发出，断连判定只按实际发出的请求计数。桌面 watcher 的 revision 轮询 SHALL 按当前 endpoint 区分频率：本地 endpoint 为进程内读取，SHALL 保持 250ms 间隔发出变更通知；WSL endpoint 的每次轮询都是一次 bridge 往返，间隔 SHALL NOT 小于前端 revision 轮询间隔，MUST NOT 以高频与 stop/decide 等用户操作竞争同一连接，实时刷新与断连判定由前端单飞轮询负责，watcher 在 WSL 下只作低频兜底。watcher 读取失败 SHALL 只在进入失败状态时记录一次日志、恢复后 SHALL 发出一次变更通知；环境切换（本地与 WSL 之间）后 watcher SHALL 按新 endpoint 的频率轮询，MUST NOT 拿旧环境的 revision 或失败状态与新环境比较。WSL 核心侧的 revision 请求 SHALL 绕过普通操作的调度队列直接响应，MUST NOT 因长操作占满调度池而排队、被判繁忙或等到预算耗尽断开连接。

#### Scenario: revision 持续失败

- **WHEN** revision 轮询连续失败达到阈值
- **THEN** 界面显示连接中断提示并置为不可用，不再假装数据仍是最新

#### Scenario: 断连后恢复

- **WHEN** revision 轮询在失败后首次成功
- **THEN** 界面立即刷新快照，刷新成功后断连与刷新失败的旧提示清除

#### Scenario: 慢操作期间轮询不堆积

- **WHEN** 一次 revision 请求因 WSL 慢操作或读超时长时间未返回，轮询定时器反复触发
- **THEN** 后续轮次全部跳过、只保留该一个在途请求；它结算后下一轮轮询恢复发出

#### Scenario: 刷新成功不误清其他错误

- **WHEN** 界面正显示操作失败等非刷新来源的错误，此时快照刷新成功
- **THEN** 该错误提示保留，不被刷新成功清除

#### Scenario: WSL 长操作期间 watcher 不抢通道

- **WHEN** 当前环境为 WSL 且有长操作占满核心调度池，用户点击停止或审批决定
- **THEN** watcher 的 revision 轮询间隔不小于前端轮询间隔，不以每秒多次的频率与用户操作竞争连接；revision 请求绕过普通调度队列直接响应，不排队也不被判繁忙

#### Scenario: 本地与 WSL 切换后 watcher 跟随新环境

- **WHEN** 用户在本地与 WSL 之间切换环境
- **THEN** watcher 按新 endpoint 的频率轮询并发出变更通知，旧环境的 revision 与失败状态不影响新环境的通知与日志

### Requirement: 选中任务不在列表时不永久载入且错误可见

选中任务不在当前任务列表时，桌面界面 SHALL 区分载入中与载入失败：快照刷新仍在进行（或操作未完成）时显示载入中并提供返回首页入口；最近一次快照已结算仍无该任务（刷新失败，或环境断连导致列表不完整而保留选中）时 SHALL 显示无法载入并提供重新载入与返回首页入口，MUST NOT 永久停留在载入中。错误提示 SHALL 在有选中任务时显示，即使该任务不在列表中，MUST NOT 因任务缺失被隐藏；无选中任务时错误由首页内联显示，不重复弹出。

#### Scenario: 新建任务后刷新失败

- **WHEN** 新建任务已选中，但随后快照刷新失败、任务未进入列表
- **THEN** 界面显示无法载入与重新载入、返回首页入口，并显示刷新错误，不停留在载入中

#### Scenario: 断连时选中任务不在列表

- **WHEN** 环境断连、任务列表不完整，选中任务不在列表中
- **THEN** 界面显示无法载入与重新载入、返回首页入口；重新载入成功且任务出现后进入会话，任务确已不存在时回到首页

#### Scenario: 刷新进行中

- **WHEN** 选中任务尚未进入列表且快照刷新仍在进行
- **THEN** 界面显示载入中，并可返回首页，不被误报为载入失败

### Requirement: 启动失败对用户可见且留日志

桌面端启动失败（home 解析失败或 Tauri Builder/setup 失败）SHALL 把错误追加写入日志文件（优先 Vela home 下 `startup-error.log`，home 未知或写入失败时退到系统临时目录），并在 Windows 上弹原生对话框显示错误与日志路径，MUST NOT 只向 stderr 输出——release 是 GUI 子系统，用户看不到控制台。日志文件 SHALL 有大小上限，超限时下次写入先截断；对话框中的错误文本 SHALL 截断到可读长度，完整错误保留在日志中。

#### Scenario: home 解析失败

- **WHEN** 用户主目录缺失等原因使 home 解析失败
- **THEN** 错误写入临时目录日志并弹出对话框说明错误与日志路径，进程以非零码退出，不再是双击无反应

#### Scenario: Builder 或 setup 失败

- **WHEN** Tauri Builder 运行或 setup（如核心打开失败）返回错误
- **THEN** 错误追加到 home 下 `startup-error.log` 并弹出对话框显示错误与该日志路径

#### Scenario: 日志也写不进去

- **WHEN** home 与临时目录都无法写入日志
- **THEN** 对话框仍显示错误本身，并注明日志文件也无法写入

### Requirement: 设置页操作失败也刷新列表且不并发重入

设置页操作（引擎/MCP/策略/环境等）无论成功或失败 SHALL 刷新背后的快照列表：操作可能部分成功后才失败（如 MCP 添加成功、探测失败），MUST NOT 因失败不刷新而掩盖已生效的变更、诱使用户重试重复添加；失败 SHALL 显示错误提示。设置页操作 SHALL 同步防重入，同一时刻只允许一个在飞，连点或并发调用 MUST NOT 发出第二次操作。记忆开关 SHALL NOT 乐观更新：后端确认前保持旧值，切换进行中禁用，失败保留旧值并提示。

#### Scenario: 添加成功但探测失败

- **WHEN** 用户在设置页「添加并探测」MCP，添加成功但探测抛错
- **THEN** 界面显示探测错误，同时刷新列表使已添加的 MCP 可见，用户可在原条目上重试探测而不是重复添加

#### Scenario: 设置页操作连点

- **WHEN** 一个设置页操作尚未完成时用户再次触发同一或其他设置页操作
- **THEN** 第二次调用被拒绝，不发出并发操作，先完成的操作也不会提前清掉 busy

#### Scenario: 记忆开关切换失败

- **WHEN** 用户切换记忆开关且后端调用失败
- **THEN** 开关保持切换前的值并显示错误，切换期间开关禁用、不得并发发出第二次切换

### Requirement: IPC 命令契约由 CI 校验

桌面端 IPC 命令名与参数名是前端字符串与 Rust 标识符两处声明，CI SHALL 校验两者一致（xtask `check-ipc-contract`）：前端每个字面量 `invoke('vela_...', { ... })` 的命令名 MUST 存在于操作目录或显式注册的桌面命令中，参数键 MUST 与 Rust 参数名按 camelCase 对应（必填参数不得省略、未知键不得发送、`Option` 参数可省略）；显式 `#[tauri::command]` MUST 出现在 handler 注册列表中；无头验收 fixture mock 的命令名 MUST 仍是真实桌面命令。前端不再直接调用但保留注册的命令 SHALL 显式登记，登记清单只许缩小：新出现未调用命令或登记项已失效时 CI MUST 失败，迫使同步更新登记。非字面量命令名或参数对象 MUST 被拒绝而不是跳过校验。

#### Scenario: 只改一侧命令名

- **WHEN** 开发者只重命名前端 invoke 的命令名或只重命名桌面端命令
- **THEN** CI 的 IPC 契约检查失败并指出漂移的命令，不等运行时报 command not found

#### Scenario: 参数键与 Rust 参数不一致

- **WHEN** 前端发送的参数键拼写与 Rust 参数的 camelCase 形式不一致、省略必填参数或发送未知键
- **THEN** CI 的 IPC 契约检查失败并指出命令与参数

#### Scenario: 条件 spread 的每个分支都校验

- **WHEN** 前端用条件 spread 发送可选参数（如 `...(baseRef === undefined ? {} : { baseRef })`），且任一分支的对象字面量含拼写错误或未知键，或某分支不是对象字面量
- **THEN** CI 的 IPC 契约检查失败并指出命令与参数，不因空分支在前而跳过后面的分支

#### Scenario: fixture mock 已删除命令

- **WHEN** 无头验收 fixture 仍 mock 一个已删除或已改名的桌面命令
- **THEN** CI 的 IPC 契约检查失败，而不是让 mock 按旧名假绿
