## Why

左侧自研 AgentHarness（`vela-builtin`）的工具面已经从 4 个文件工具长到 10 个常驻工具（4 个文件工具 + 1007 轨道 I 的 6 个 `vela_*`），受信任仓库还会条件追加 `mcp_call`，共 11 个。但声明与分发仍是两处维护：`tools()` / `tools_for()` 硬编码声明清单，`Turn::tool` 再用 `match` 按名字分发，新增工具漏改一处就会出现「模型看得见却调不动」或「能调却没声明」。同时每个工具没有结构化的风险与范围标记，1010 的权限系统无从下手；内置命令只有 `/status` `/compact` `/mcp` 三个 if-else 分支，`/skills` `/hooks` `/agents` `/memory` 无处查询各自状态；`tool.result` 虽有 `durationMs`，但结果是否被截断不可见、耗时也没有分位数汇总。按 [ROADMAP.md](../../../../ROADMAP.md) 与 [docs/roadmap/v0.1.1009.md](../../../../docs/roadmap/v0.1.1009.md)，`v0.1.1009` 把工具系统收口为**可注册、可描述、可观测**的一套框架，为 1010–1014 铺结构化输入。

## What Changes

- **工具注册表（声明 + handler 组路由）**：工具的声明（name、description、inputSchema）与 handler 组路由在注册表同一处登记，`tools()` / `tools_for()` 的模型可见清单从注册表派生，`Turn::tool` 先按注册表路由到 handler 组；handler 组内部仍保留逐工具 `match` 臂，本版不消除。新增工具需加注册表条目，并在所属 handler 组内补对应 `match` 臂；声明与分发不漂移的保证来自遍历注册表的探针测试（逐条目探活分发），而非「只改一处」。重名注册必须响亮失败，不允许静默覆盖或后写者胜。未注册工具既不出现在模型清单里，也不可被分发执行。
- **工具分级标记（只标记，不门禁）**：每个注册条目带 `risk`（`read` / `write`）与 `scope`（`workspace` / `vela` / `external`）两个维度，11 个工具逐一标注（见 spec 的标记表），为 1010 权限系统提供结构化输入。本版不据此拦截、放行或改变任何现有审批行为；`write_file` 的既有审批与 `mcp_call` 的既有授权校验保持不变。标记是内部元数据，不进入模型可见的工具 Schema。
- **Context Engineering 兼容**：注册表改造不得破坏 Append-Only 稳定前缀——`System Prompt → 固定排序工具 Schema → 仓库 AGENTS.md`（[AGENTS.md §3.4](../../../../AGENTS.md)）。工具 Schema 按工具名确定性排序，`mcp_call` 的服务器枚举列表排序，同一仓库与同一工具集下连续两次 `context_prefix` 逐字节相同；动态时间与任务状态仍只经 `append_dynamic` 追加在最新 `user` 消息尾部。
- **内置命令注册表 + 四个新命令**：命令的名称与说明在注册表集中登记，处理分发可仍保留在 `Turn::run` 的 `match` 中（本版不宣称单一入口分发）；既有 `/status` `/compact` `/mcp` 语义不变；新增 `/skills` `/hooks` `/agents` `/memory`，分别列出各自能力与状态——`/skills` 列出 skills 目录条目（不声称已装载），`/memory` 给出条目计数与位置。无配置时各自以 JSON 布尔 / 字段形式明确表示空态——不报错、不空白、不堆说明文字，也不虚构不存在的条目。未知斜杠命令不被吞掉，仍按普通输入处理。
- **工具结果可观测**：`tool.result` 事件补 `truncated` 与 `previewTruncated` 两个布尔标记——`truncated` 只表示结果级截断（结果被工具自身上限截断时为 `true`，恰达上限不算截断），`outputPreview` 的预览截断只记入 `previewTruncated`、不混入 `truncated`；ACP 外部 agent 的 `tool.result` 同样携带这两个字段。基于已落库 `tool.result` 的 `durationMs` 提供分位数统计（计数、p50、p95、最大值），在 `/status` 中可查：样本取最近 1000 条、全工具聚合，时长含人工审批等待（`write_file` / `mcp_call`），缺失或为 0 的 `durationMs` 不计入样本；无样本时计数为 0、p50 / p95 / 最大值逐字段为空。不新增事件 kind，不改表结构；历史事件缺少新字段时消费方必须容忍。
- **承接 1007 轨道 I**：6 个 `vela_*` 工具全部纳入统一注册表（含 `risk` / `scope` 标记）；`vela_create` 不限制单 turn 建任务数量的行为（用户 2026-12-14 决策）保持不变且可观测——每次调用都有成对的 `tool.call` / `tool.result`，成功结果含新建任务 ID，失败（引擎未验证、槽位或端口耗尽等）显式报错、不静默失败，且不自动派发指令。

## Capabilities

### New Capabilities

- `tool-system`: 工具注册表（声明 + handler 组路由，探针测试防漂移）、`risk` / `scope` 分级标记、内置命令注册表（名称 + 说明集中登记，分发可保留 `match`）与四个新命令的 JSON 空态、`tool.result` 的 `truncated` / `previewTruncated` 标记与 `durationMs` 分位数口径，以及 `vela_create` 不限量建任务的可观测口径。

### Modified Capabilities

- 无（`agent-kernel` 的稳定前缀与受控工具、`builtin-kernel-tools` 的 `vela_*` 行为口径不变；本变更只在其上加注册与观测层，归档时再决定是否回写基线）。

## Impact

- **受影响代码**（实现分布在三个并行分支，见下）：
  - `crates/vela-core/src/kernel.rs`（工具注册表声明与 handler 组路由、`ToolSpec` 分级标记、命令注册表与四个新命令、`tool.result` 的 `truncated` / `previewTruncated` 与分位数汇总、探针与空态测试）
  - `crates/vela-core/src/acp.rs`（ACP 外部 agent 的 `tool.result` 加性补 `truncated` / `previewTruncated` 字段）
  - 可能涉及 `crates/vela-core/src/lib.rs`（若分位数汇总需要按任务查询 `tool.result` 事件的只读接口）
- **数据库与依赖**：零 SQLite schema 变更（事件 payload 只加字段）；零新增第三方 Rust crate 依赖（复用检索结论见 [design.md](design.md)）。
- **兼容性**：不改动 `operator_policies` / `session_grants` 权限分表；ACP 外部 agent 的 `tool.result` 仅加性补 `truncated` / `previewTruncated` 字段，其余 ACP 适配器链路不变；模型可见工具清单的名称、描述与 Schema 语义不变；历史 `tool.result` 事件无 `truncated` / `previewTruncated` 字段，消费方按「未知」容忍，不回填。
- **前端**：无必需改动；新字段为事件 payload 的加性扩展，既有无边框工具折叠行可继续只消费原有字段。

## 实现状态（分支未合并）

本变更的文档与实现并行推进，基于 `main`（`2da8d83`）：

| 分支 | 承接范围 | 状态 |
| :--- | :--- | :--- |
| `feature/1009-registry` | 工具注册表、`risk` / `scope` 标记、稳定前缀、6 个 `vela_*` 纳入 | 实现中，未合并 |
| `feature/1009-commands` | 命令注册表、`/skills` `/hooks` `/agents` `/memory` 与空态 | 实现中，未合并 |
| `feature/1009-observability` | `truncated` 标记、`durationMs` 分位数、`vela_create` 可观测 | 实现中，未合并 |
| `feature/1009-openspec` | 本 OpenSpec 四件套与 roadmap 状态更新（纯文档） | 本分支 |

验证口径严格区分三档：**自动化通过**（单测 / CI）、**本机实测通过**（Linux 开发机实跑）、**未验证**。截至本提案写入时，三个实现分支均未合并，其自动化结果未在本分支核验；Windows 真机验收（真机桌面、真实模型 turn、Worktree 建任务全链路）**未验证**，是本版收口前的开放项。不得以本提案或分支存在宣称 DoD 已达成。

## 边界 / 未覆盖

- **不做权限门禁**——归 `v0.1.1010`。本版只输出 `risk` / `scope` 标记，不拦截、不放行、不新增审批卡片。
- **不新增 MCP Server**——归 `v0.1.1014`。`mcp_call` 仍是既有 MCP 客户端入口，只纳入注册表并打标记。
- **不做 Skill 系统**——归 `v0.1.1011`。`/skills` 本版只列出 skills 目录条目报告现状（目录为空或不存在时 JSON 字段明确空态），不装载、不安装、不解析 `SKILL.md`，也不声称条目已装载或已验证。
- **不做终端交互工具**（`terminal_open` / `write` / `resize`）——维持 1007 轨道 I 的否决结论；Agent 工具面不提供终端入口。
- **不做 `vela_prompt` / `vela_commit`**——其 `active` 检查决定在 turn 内必然失败，除非 1015 改并发语义。
- 不新增事件 kind、不改 SQLite schema、不引入向量记忆或第三方分词器。
