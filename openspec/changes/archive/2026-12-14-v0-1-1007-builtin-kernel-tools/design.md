## Context

`vela-builtin` 通过进程内 `KernelWork` 运行，`Turn` 持有 `Arc<Core>`。本次扩展现有 `tools()` 和 `Turn::tool`，在四个工作区工具之外增加五个查询工具和一个创建工具。原有的 `mcp_call` 仍取决于仓库配置。

## Goals / Non-Goals

**Goals:**

- 内置 chat 的模型能查询 Vela 状态（任务、事件、Diff、审批），并新建任务。
- 工具走既有 `tool.call` / `tool.result` 事件，界面零改动。
- 不引入新依赖、不改 `Core` 公开 API、不改数据库。

**Non-Goals:**

- 不做工具层审批门禁（按用户决策延后）。
- 不开放 `trust` / `set_policy` / `add_engine` / `add_mcp` / `register`。
- 不开放终端交互（ConPTY 按键映射）。
- 不开放 `archive` / `sleep` / `wake`。
- 不做 `vela_prompt` / `vela_commit`（见下方 D2）。

## Decisions

### D1：工具全部加 `vela_` 前缀，与文件工具区分

现有 4 个工具无前缀（`read_file` / `glob` / `grep` / `write_file`）。新工具用 `vela_tasks` / `vela_events` 等前缀。

理由：两类工具的作用域完全不同——一类只动任务工作区，一类动 Vela 全局状态。前缀让模型在 `tools()` 列表里一眼分清，也方便未来给 `vela_*` 单独加门禁。替代方案：不加前缀，靠描述区分。不采用——描述是给模型看的散文，名字才是结构化信号。

### D2 首版只查询和创建任务

在受管任务上先生成有效提交预览，再启动内核轮次。测试 `prompt_and_commit_are_rejected_while_a_kernel_turn_is_running` 确认 `Core::prompt` 与 `Core::commit` 对该任务返回运行中错误。两者检查的是目标任务，不能由此断言向其他空闲任务派发也会失败。首版保留每任务单轮执行的约束，不注册 `vela_prompt` 或 `vela_commit`。`Core::queue` 的语义是向运行中的任务追加追问。

### D3：`vela_approvals` 从 `events` 推导，不碰 `active` 内存

重启恢复和 `vela_approvals` 共用私有查询 `pending_requests`。按任务 ID 与请求 ID 取最新的 `permission.request`，用 `EXCEPT` 排除其后存在匹配 `permission.decision` 的请求。旧决策不会消掉后来复用编号的请求，跨任务同号也互不影响。返回任务、请求 ID、目标、规则名和原因。

### D4：`vela_create` 直调 `create_with_engine`，接受引擎未探针的失败

`title` 必填，`repo` 默认取当前任务的仓库，`engine` 默认为 `vela-builtin`。始终创建受管工作树。复用仓库信任、引擎准入与资源分配检查，未验证的引擎返回 ID、状态与原因。自动探针会运行外部命令，因此遇到未验证的引擎直接失败。

### D5：输出截断与分页

- `vela_events` 默认 200 条，上限 500 条，按 `seq > cursor` 升序读取。与 `Core::events` 共用私有 `event_page`，在 SQL 层限制行数。空页保留原游标。
- `vela_diff`：超过 256 KiB 截断并返回 `truncated: true`。`workspace::diff` 无内置上限，可能返回数十 MB。
- `vela_tasks` 只列未归档受管任务，默认省略绝对路径。`includePaths: true` 可展示工作树路径，原有文件工具仍受当前工作区边界约束。

### D6：工具调用复用既有事件，不加新事件类型

`Turn::tool` 已在调用前后写 `tool.call`（`kernel.rs:617`）与 `tool.result`（`kernel.rs:636`）。新工具走同一路径，**不新增事件 kind**。

理由：`apps/native` 已能渲染 `tool.call` / `tool.result` 为无边框内联折叠行（`DESIGN.md` §5）。新增 kind 意味着 UI 也要改，违反「界面零改动」目标。

## Risks / Trade-offs

- `vela_create` 不计入其他工具的每轮 8 次调用限制。创建会占用工作树、槽位和端口，仍受可用资源、上下文和模型预算约束。用户可查看每次调用记录。
- 工具层审批延后。创建走 `workspace_lock` 和现有仓库信任检查，不能依靠 `Core::decide` 拦截未进入审批的创建操作。
- 查询结果进入模型上下文。事件、任务详情与 Diff 可能包含私有数据，需考虑所配置模型的处理边界。

## 复用检索

GitHub 检索词为 `vela agent harness worktree language:rust fork:true`、`worktree agent orchestration language:rust fork:true`、`repo:openai/codex`、`repo:rusqlite/rusqlite`。检索时后面三个候选项目均在最近两天有推送，以下链接固定到核对时的 HEAD。

- [Vela 上游](https://github.com/jack-oliver-123/vela/tree/9f2ca4051bc197559826c6b187fb99b8b8791615) 与本地基线一致。直接复用原生内核、Git 工作树、工具事件和现有 [rusqlite](https://github.com/rusqlite/rusqlite/tree/0c2ff33d0441d9986e0c11121650eeae643d96a6)（MIT）。实际构建沿用 `Cargo.lock` 中的版本，已在 Windows x64 上运行。
- [Codex CLI](https://github.com/openai/codex/tree/4a0dc511098c2890dc31eedc744a61a3845dc4bc)（Apache-2.0）支持 Windows。其独立 Agent 运行时无法直接提供当前进程的 `Core` 任务、事件及审批投影。
- [Loom](https://github.com/2AMLogic/loom/tree/3d42b09cd181756addc2e977a4b07f13d00c49ca)（MIT）的工作树编排依赖独立守护进程和 GitHub 标签，发布目标仅列 macOS 与 Linux，未列 Windows x64。

本次只增加 Vela 工具适配与共享查询，没有引入新依赖。

## Migration Plan

无需数据或配置迁移。回滚时恢复原内核和查询实现，保留已创建的工作树、任务及事件记录。

## Open Questions

- **已决**：`vela_create` **不限制单 turn 建任务数**，由 AI 判断或用户在指令中指定。风险（连续建任务占用槽位与端口）写入 Risks，不靠硬限制解决。
- **已决**：`includePaths` 默认为 `false`，仅影响列表展示。
- **已决**：`vela_approvals` **不返回** `riskLevel` 与 `allowSessionOption`。理由：这两项指向「能不能批、怎么批」，属于裁决语义；工具定位是「看有哪些待审」，多给字段会把模型往裁决方向引。模型需要时可告知用户去 GUI 看详情。
