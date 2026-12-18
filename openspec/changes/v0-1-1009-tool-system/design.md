## 背景与现状（查代码核实，基线 `main` `2da8d83`）

- 工具声明：`crates/vela-core/src/kernel.rs` 的 `ToolSpec { name, description, schema }` + `tools()` 硬编码返回 10 个（4 个文件工具 + 6 个 `vela_*`）；`tools_for()` 在仓库受信任且启用了 MCP 服务器时再条件追加 `mcp_call`（服务器列表已排序）。共 11 个工具名。
- 工具分发：`Turn::tool` 用 `match` 按名字分四路——`write_file` 走审批写入、`vela_*` 前缀走 `vela_tool`、`mcp_call` 走 `Core::mcp_call`、其余走 `run_tool`（文件工具）。声明与分发两处维护，靠人工对齐。
- 稳定前缀：`context_prefix` 已按工具名排序后序列化 Schema，1008 已补逐字节确定性测试与 `append_dynamic` 接入。本版是保持不回归，不是重做。
- 内置命令：`command()` 是 if-else 精确匹配 `/status` `/compact`，`/mcp` 允许带参数；`Turn::run` 内再按命令名分支处理。
- 可观测：`Turn::tool` 已写成对的 `tool.call` / `tool.result`，后者含 `status`、`durationMs`、`outputPreview`（预览截到 1000 字符）；`vela_diff` 返回值内已有 `truncated`，但事件级无截断标记，`read_file`（100000 字符）、`glob` / `grep`（1000 条）的截断完全静默。耗时只有单点 `durationMs`，无分位数汇总。
- `vela_create` 已豁免单 turn 8 次有界工具调用上限（用户 2026-12-14 决策），且每次调用已有事件留痕；本版补的是「纳入注册表 + 失败与计数可观测口径固化」，不是改限量语义。

## 关键决策

### D1. 静态注册表：声明与 handler 组路由同条目，组内 match 保留

注册表是编译期静态表：每个条目同时持有声明（name、description、inputSchema、`risk`、`scope`）与 handler 组路由标识（分发枚举）。`tools()` / `tools_for()` 从注册表投影出模型可见清单，`Turn::tool` 先按注册表路由到 handler 组；handler 组内部逐工具的 `match` 臂本版保留、不消除，因此新增工具仍需两处改动（注册表条目 + 组内 `match` 臂），本文不宣称「只改一处」或单一入口分发。声明与分发不漂移的保证是遍历注册表的探针测试：逐条目探活其分发路径，忘加组内 `match` 臂时测试必须失败，而不是运行时才报错。理由：工具集是封闭的 11 个、无运行时插件装载需求（Skill 装载归 1011、MCP Server 归 1014）；重名在构建注册表时响亮失败。`mcp_call` 是唯一动态条目：其 Schema 依赖已启用服务器列表，仍经同一注册表条目构造（条件出现 + 枚举排序），不走旁路追加。

### D2. risk / scope 是内部元数据，不进模型上下文、不触发门禁

标记只存在于注册表条目与内部查询，不序列化进工具 Schema，因此 `context_prefix` 字节不因本版改变（1008 的确定性测试继续有效）。本版任何代码路径不得读标记做拦截 / 放行决策——这是与 1010 的硬边界，避免「标记先行、门禁偷跑」。`mcp_call` 标 `write` / `external`：外部工具副作用不可知，保守标记让 1010 默认从严，而不是先假定只读再逐个纠错；将来若 MCP 工具自带只读注解，细分标记是 1010 / 1014 的事。`vela_diff` 标 `vela` 而非 `workspace`：它读的是「某个 Vela 任务的」差异，作用域是 Vela 状态面，与其余 `vela_*` 一致。

### D3. 命令注册表与工具注册表分开两张表

命令是人类输入面、工具是模型调用面，信任边界与参数形态都不同，合并成一张表只会互相污染。命令注册表条目 = 名称 + 说明，集中登记；处理分发可仍保留在 `Turn::run` 的 `match` 中，本文不宣称名称、说明与处理同处注册或单一入口分发。`/status` `/compact` 精确匹配、`/mcp` 带参数的既有匹配语义逐项保留，未知斜杠命令仍落回普通输入路径（不吞、不报错）。四个新命令只读报告状态：`/hooks` 只列不执行，`/memory` 给计数与位置不倾倒全文，`/skills` 列出 skills 目录条目（Skill 系统归 1011，本版不装载、不声称条目已装载或已验证，目录为空或不存在时为空态）。空态以 JSON 布尔 / 字段形式表示（布尔标志、空集合、零计数），不要求一句散文说明，不预告功能、不堆说明（LESSONS L-11）。

### D4. truncated 只表结果级截断，previewTruncated 分开；分位数口径明示

`tool.result.truncated` 只反映结果级截断「工具结果被其自身上限截断」，与返回值内既有标记（如 `vela_diff`）一致；`outputPreview` 的 1000 字符预览截断是展示层行为，单独记入 `previewTruncated` 字段，不混入 `truncated` 的语义（否则几乎每条大结果都为真，标记失去区分度，消费者也无法区分「预览被剪」与「结果真丢」）。恰达上限不算截断——结果恰达工具上限时 `truncated=false`，预览恰达 1000 字符时 `previewTruncated=false`；各工具需在截断前判定是否超限（如 `glob` / `grep` 先数后截）。ACP 外部 agent 的 `tool.result` 同样携带 `truncated` / `previewTruncated` 字段，缺失与 `false` 不再不可区分。分位数不落新表、不写新事件：从已落库 `tool.result.durationMs` 现算（最近秩法，确定性可复现），经 `/status` 输出。口径明示：样本取最近 1000 条（采样上限，计数为样本数、不超过 1000）；全工具聚合、不按工具分组；时长含人工审批等待（`write_file` / `mcp_call` 的审批耗时计入，p95 可能被审批主导，不得读作纯执行耗时）；缺失或为 0 的 `durationMs` 排除出样本、不拉低分位。无样本时统计对象仍存在，计数 0，p50 / p95 / 最大值逐字段为空（不整体为 null、不以 0 冒充）。历史事件无 `truncated` / `previewTruncated` 字段按未知容忍，不回填。

### D5. 不新增事件 kind、不改 schema、不加依赖

全部可观测增量走既有 `tool.call` / `tool.result` 的 payload 加字段；消费方（界面折叠行、事件回放）对未知字段天然容忍。零 SQLite schema 变更使本版可独立合并与回滚，不与三个实现分支的合并顺序耦合。

## 复用检索记录（AGENTS.md §3.6）

检索由协调方先行完成，本文作者于 2026-12-18 经 docs.rs 复核候选的形态描述（见下「复核」列），并于同日按 §3.6 逐字段复核许可证、最近提交 / 维护活跃度、Windows x64 支持与可固定 SHA（见表内「§3.6 核验」逐项标注；查不到的字段逐项标「未核验」，不以整表一句话带过）。三者均未被采用，不存在引用外部代码的前提；若将来重启任一候选，必须先补齐其标「未核验」的字段再谈集成。

- **检索关键词**：`Rust agent tool registry ToolSpec dispatch`、`rig-core ToolSet`、`rmcp tool registry`。

| 候选 | 形态（检索结论） | 复核（2026-12-18，docs.rs） | 不采用原因 |
| :--- | :--- | :--- | :--- |
| rig / rig-core 的 `ToolSet` + registry（docs.rs 上 rig 0.43、rig-core 0.21 一带） | async `Tool` trait + agent runtime 的工具注册与分发 | rig 的工具注册表位于 agent runtime 层（`agent` feature），`ToolSet` 为插入序命名注册集合，契约层在 rig-core | 引入它等于引入整套 async agent 运行时：会替换现有同步内核分发，并把工具 Schema 的序列化与排序控制权交给上游，直接威胁 Append-Only 稳定前缀（§3.4）与逐字节确定性；依赖重量与 11 个静态工具完全不成比例。§3.6 核验（2026-12-18）：许可证 MIT（docs.rs 上 rig-core 的 Cargo.toml `license = "MIT"`，仓库 `0xPlaygrounds/rig`）；活跃度近期活跃（2026-11 有新版本发布记录，确切最近提交 SHA / 日期未核验）；Windows x64 支持未核验（未做 Windows 构建）；可固定 SHA 未核验具体值（仓库公开、原则上可按 git rev 固定，本次未核具体 SHA） |
| dar-tool-registry（crate 名 `tool_registry`） | async executor + host extension service 模型，面向 MCP bridge 的注册表 | docs.rs 确认其定位为 host-side extension tool registry：扩展在 `register()` 阶段向共享注册表登记 `ToolSpec` + boxed async `ToolExecutor`，供 host MCP bridge 枚举与分发；重名注册为硬错误 | 它的模型是「扩展向宿主注册、MCP bridge 对外暴露」，与本版「内核内部静态表」不是同一问题；为 11 个工具的静态表引入新依赖与 async executor 抽象，还会提前卷入 1014 的 MCP Server 边界。§3.6 核验（2026-12-18）：许可证未核验（docs.rs 页面未给出许可证字段，本次检索未查到）；最近提交 / 维护活跃度未核验；Windows x64 支持未核验；可固定 SHA 未核验（未确认其源仓库） |
| rmcp | MCP 协议的官方 Rust SDK（client / server）；已是树内依赖（`crates/vela-core/Cargo.toml:19`，`=3.13.0`，`server` / `macros` / `transport-io` features），并已用于 server 侧（`crates/vela-core/src/bin/vela-mcp.rs`、`crates/vela-core/src/mcp_server.rs`） | docs.rs 确认其为官方 MCP SDK，工具面是 server 侧 `#[tool_router]` 路由与 client 侧 `list_tools` / `call_tool`；树内用法经查代码核实 | 它是协议 SDK，不是内核内部注册表——这是唯一有效的不采用论点：协议 SDK ≠ 内核注册表，其 server 侧工具路由服务于 MCP 协议暴露，不承担内核工具声明、`risk` / `scope` 标记与 handler 组路由。「提前做 MCP Server」不成立（rmcp 已在树内并用于 server 侧），不以此为据。现有 `mcp_call` 路径不因本版更换。§3.6 核验（2026-12-18）：许可证 Apache-2.0（crate 元数据；仓库 LICENSE 为 MIT → Apache-2.0 过渡文本，未逐文件核对）；活跃度近期活跃（2026-12-15 有新版本发布记录，确切最近提交 SHA / 日期未核验）；Windows x64 支持未核验（虽为树内依赖，本 docs 分支未做 Windows 构建验证）；可固定 SHA 未核验具体值（仓库 `modelcontextprotocol/rust-sdk` 公开、原则上可按 git rev 固定，树内现以 `=3.13.0` 版本固定） |

**结论**：借概念、不引依赖。借入的三点——重名注册硬拒绝（dar-tool-registry）、工具条目携带 read / write 类元数据（rig 与 dar-tool-registry 均有对应概念）、截断与耗时可观测（注册表 handler 组路由点的天然产物）——都在树内以静态注册表实现，零新增第三方 crate。这不是「自己写更快」的跳过检索：候选的运行时形态（async agent runtime / extension host / 协议 SDK）与本版的同步静态表、稳定前缀红线和版本边界逐项冲突，理由如上表。

## 分支与合并顺序

实现分布在三个基于 `main` 的并行分支，互不依赖本提案的合并：`feature/1009-registry`（注册表、标记、前缀、`vela_*` 纳入）、`feature/1009-commands`（命令注册表与四命令）、`feature/1009-observability`（`truncated`、分位数、`vela_create` 可观测）。三者都可能触碰 `kernel.rs`，合并时以注册表分支先行、其余 rebase 后逐项跑确定性与事件测试为准；本 docs 分支（`feature/1009-openspec`）不含代码，可任意顺序合并。截至本文写入，三分支均未合并，自动化结果未在本分支核验。

## 验证口径

- **自动化通过**：注册表遍历探针（逐条目分发探活，防组内 `match` 臂遗漏）、重名拒绝、标记表逐项、命令 JSON 空态、`truncated` / `previewTruncated` 三态（超限 / 未超 / 恰达，且预览截断不置 `truncated`）、分位数手算对照（含最近 1000 采样上限、缺失 / 零 `durationMs` 排除、无样本逐字段为空）、`context_prefix` 逐字节（含乱序注册与乱序 MCP 配置）、`vela_create` 多次创建与失败留痕——全部应以单测固化，随实现分支提交。
- **本机实测通过**：Linux 开发机上跑通上述测试与文档断链检查，只证明逻辑与文档自洽。
- **未验证**：Windows 真机验收——真机桌面里四命令的实际呈现、真实模型 turn 中 11 工具的调用与事件呈现、`vela_create` 真建 Worktree 全链路（含 Job Object 回收）。此项在真机跑完前保持开放，不以自动化或 Linux 结果替代（LESSONS L-07 / L-14）。

## 风险与开放问题

- 三个实现分支同改 `kernel.rs`，合并冲突面集中在 `Turn::tool` 与 `command()` 附近；靠「注册表先行 + rebase 后全量测试」控制，不预先抽共享模块。
- `glob` / `grep` 的 `truncated` 需要先判定超限再截断，扫描成本不变但实现细节易错（恰达上限误报）；spec 已把三态写成场景，测试必须覆盖恰达上限。
- 分位数样本范围（当前任务 vs 全局）以实现分支为准，spec 已锁定「从已落库 `tool.result` 计算、最近 1000 条采样上限、全工具聚合、含审批等待、缺失 / 零时长排除、`/status` 可查、无样本计数 0 且逐字段为空」；若实现选择全局口径，归档时回写 spec 注明范围。
- `/agents` 的列举口径（引擎列表 vs 外部 Agent）以实现分支为准，spec 锁定空态与「列出已注册者及状态」；1013 SubAgent 落地时再扩展语义。
