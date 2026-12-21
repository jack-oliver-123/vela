# 开源 AgentHarness 调研与 Vela 落位

**结论：只吸收机制，不复用代码与运行时。**

开源 coding agent harness 已经验证了一批成熟做法——权限规则分层、Hook 事件全生命周期、SubAgent 生命周期、Agent Skills 渐进披露、工具输出预算与压缩账本、循环检测、计划模式与会话分支。Vela 的 `vela-builtin` 内核在工具注册表、审批分表、`events.seq`、Git Worktree 与 Windows Job Object 上已有自己的真相源，直接引入任何外部 harness 都会撞 `AGENTS.md §1/§3` 的红线。本调研把可借鉴的机制拆到 [v0.1.1011](roadmap/v0.1.1011.md)–[v0.1.1014](roadmap/v0.1.1014.md)、[v0.1.1016](roadmap/v0.1.1016.md)、[v0.1.1018](roadmap/v0.1.1018.md) 与新增的 [v0.1.1022](roadmap/v0.1.1022.md)。

核验日期：2026-12-21。核验方式：GitHub API 读取仓库元数据、许可证、最新 release 资产与 HEAD SHA；raw 读取源码与文档；**未克隆构建、未运行任何外部 harness**。

## 一、复用检索记录（`AGENTS.md §3.6`）

检索关键词：`agent harness`、`coding agent harness`、`open source coding agent`、`tool loop permissions compaction subagents`、`Agent Skills specification`；候选来源为 GitHub 仓库搜索与已知上游项目。

| 项目 | 许可证 | 语言 | 活跃度（最近 push） | HEAD（固定 SHA） | Windows x64 | 复用判断 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| [openai/codex](https://github.com/openai/codex) | Apache-2.0 | Rust | 2026-12-21 | `fe973433d0067549b7a9ac483af722466478017d` | 有 x86_64-pc-windows-msvc 发布资产与 `windows-sandbox-rs` | **参考**：应用内 workspace crate，协议与沙箱绑定 Codex，不作为依赖 |
| [anomalyco/opencode](https://github.com/anomalyco/opencode)（原 `sst/opencode` 重定向） | MIT | Rust / TypeScript | 2026-12-21 | `209043794a240d3c16452622e2c7aa2d17f97464` | 有 windows-x64 zip 与桌面 exe | **参考**：`packages/cli-rs` 工作区 `publish = false`，TS 侧依赖 Node，不复用 |
| [aaif-goose/goose](https://github.com/aaif-goose/goose)（原 `block/goose` 重定向） | Apache-2.0 | Rust | 2026-12-19 | `d7dcf763dfddd8e2fe123320fcee593c555406e6` | 有 windows-x86_64 zip / setup | **参考**：workspace 内部 crate，未作为独立 harness 库发布，不复用 |
| [charmbracelet/crush](https://github.com/charmbracelet/crush) | FSL-1.1-MIT（GitHub 识别为 NOASSERTION） | Go | 2026-12-20 | `6b6bdf829a8b287ba78b0b4fc7cc80c72f933583` | 有 Windows x86_64 zip | **仅参考机制，不复制代码**：FSL 非 OSI 开源且带竞争使用限制；Go 运行时也不符合栈锁定 |
| [google-gemini/gemini-cli](https://github.com/google-gemini/gemini-cli) | Apache-2.0 | TypeScript / Node | 2026-12-21 | `84cf74b131c2fce9c57d6f7aa7fff2602149b146` | 最新 release 未见 Windows 资产，走 Node/npm | **参考**：Node 运行时与 Vela「桌面运行不依赖 Node」冲突 |
| [earendil-works/pi](https://github.com/earendil-works/pi)（原 `badlogic/pi-mono` 重定向） | MIT | TypeScript / Node | 2026-12-21 | `8c9aa787aa4c4f57491f692a10b56f9bd355732b` | 有 windows-x64 zip，要求 Node 22.19+ | **参考**：Node 运行时，不复用 |
| [can1357/oh-my-pi](https://github.com/can1357/oh-my-pi) | MIT | TypeScript + Rust（Bun / N-API） | 2026-12-21 | `4428cb0c569f19507cea63d0390d4e2ba7706771` | 有 `omp-windows-x64.exe`（v19.8.6） | **参考**：Pi 的 fork，TS harness + ~80k 行 Rust N-API addon，运行时依赖 Bun ≥1.4.4；不直接复用 |
| [langchain-ai/deepagents](https://github.com/langchain-ai/deepagents) | MIT | Python | 2026-12-21 | `b50c41b8a8baa54218e4b640866f8eea4c7447d5` | Python 库，无独立 Windows 产物 | **参考**：Python / LangGraph 栈，不复用 |
| [SWE-agent/mini-swe-agent](https://github.com/SWE-agent/mini-swe-agent) | MIT | Python | 2026-12-18 | `eea7bc9f9c5eed05a176203c4eb8734c95d26e1e` | Python，跨平台 | **参考**：约 100 行线性循环，作为最小内核基线，不复用 |
| [OpenHands/OpenHands](https://github.com/OpenHands/OpenHands) | MIT | TypeScript / Python 服务 | 2026-12-21 | `e0e833d08c8694f62eed11fe80cf8715852c5023` | 偏容器/服务部署 | **参考**：应用层编排与 UI 参考，不作为内核依赖 |
| [anthropics/skills](https://github.com/anthropics/skills) | 仓库无许可证文件（GitHub API 404） | Markdown / 示例 | 2026-12-17 | 未固定 | 不适用 | **不复制内容**；以公开规范 [Agent Skills](https://agentskills.io/specification) 为准 |

所有候选均不满足「直接作为 Vela 依赖」：要么是应用内私有 crate / 未发布库，要么需要 Node、Go 或 Python 运行时，要么许可证不允许复制。真正可复用的是**机制与测试维度**。

## 二、机制事实与可吸收点

### 2.1 权限与审批

| 项目 | 已核验机制（源码/文档） | Vela 可吸收点 |
| :--- | :--- | :--- |
| Codex | `execpolicy` 用 `prefix_rule(decision = allow \| prompt \| forbidden, justification, match / not_match)` 声明命令前缀规则，`host_executable(name, paths)` 把 basename 回退限制到指定绝对路径（`codex-rs/execpolicy/README.md`）；`AskForApproval` 有 `untrusted / on-request / granular / never`，`SandboxMode` 有 `read-only / workspace-write / danger-full-access`；`tools/approvals.rs` 集中审批阶段，明确「人工检查点不能被 Hook、自动评审或可复用审批满足」；重试使用独立审批 ID，迟到答复不能授权新重试 | 命令前缀策略与 `justification`；沙箱/权限档位；审批与重试的绑定语义；自动化评审只能辅助、不能替代人工检查点 |
| OpenCode | `permission/policy.ts`：规则 `{action, resource, effect: allow \| deny \| ask}`；`override` 层按 last-match-wins 叠加（defaults → agent → session）；`fallback`（已保存审批）只结算 `ask`，**永不覆盖 deny/allow**；Windows/macOS 路径默认大小写不敏感，规则匹配同步忽略大小写；`permission/saved.ts` 保存项目级授权；`Unattended` 规则集用于无人值守 | 规则分层与 last-match-wins；已保存授权只作 fallback；Windows 路径大小写匹配；无人值守默认拒绝 |
| Goose | 权限模式 `Autonomous / Manual / Smart Approval`；每工具三档 `Always Allow / Ask Before / Never Allow`；Smart 模式用工具注解 + LLM judge 判断只读（请求内容视为不可信数据，非只读结果缓存为 `AskBefore`）；子 Agent 在 Manual/Smart 模式下禁用 | 权限档位与会话级切换；AI 只读判定必须与不可信输入隔离；高风险模式下收紧子 Agent 派发 |
| Crush | 模式 `Normal / Yolo / Sysadmin`；权限请求带 `GrantKey` 收窄「本会话允许」的覆盖范围；Hook 预批准绑定 `toolCallID`，不能跨调用复用；`Outcome` 区分 `granted / denied / cancelled` | 会话授权粒度与取消语义；Hook 预批准必须绑定单次调用 |
| Gemini CLI | 策略优先级 5 层（default / extension / workspace / user / admin）；规则可匹配 `toolName`、`subagent`、`mcpName`、`argsPattern`（线性时间 `SafeRegExp`）；决定只有 `allow / deny / ask_user`；审批模式 `plan / default / autoEdit / yolo` | 规则按子 Agent 与 MCP server 维度匹配；参数正则使用线性时间引擎；计划模式作为权限档位 |
| oh-my-pi | `tools/approval.ts`：审批模式 `always-ask / always-ask-cached / write / yolo`，按工具能力 tier `read < write < exec` 判定；每工具 `allow / deny / prompt` 用户覆盖；缺上下文时 fail-closed 到 `always-ask`；`approval-cache.ts` 用 `approval-cache.db` 存 session/global 授权，grant key 绑定能力 tier（读授权永不放行写）；文件夹授权只覆盖自身条目；受限目录任何模式都不能绕过；`bash-approval-policy.ts` 解析 shell AST 识别有状态内建命令与复合命令 | 审批档位与能力 tier 分离；缓存授权绑定 tier；受限目录不可绕过；命令审批基于 AST 而非字符串前缀 |

**Vela 现状**：`v0.1.1010` 已覆盖工具层门禁、`operator_policies` 与 `session_grants` 分表、L3 重查、规则名/原因透传、来源区分、文字审批与自审批防护。新增的规则维度（子 Agent / MCP server / 参数模式）、命令前缀策略、无人值守规则与 Windows 路径大小写匹配归 [v0.1.1014](roadmap/v0.1.1014.md)；不改 1010 已落地语义。

### 2.2 Hook 系统

| 项目 | 已核验机制 | Vela 可吸收点 |
| :--- | :--- | :--- |
| Codex | `protocol/src/hooks.rs` 定义 14 个事件：`PreModelRequest`、`PostModelRequest`、`PreToolUse`、`PermissionRequest`、`PostToolUse`、`PreCompact`、`PostCompact`、`SessionStart`、`SessionEnd`、`UserPromptSubmit`、`SubagentStart`、`SubagentStop`、`Stop`、`Interrupt`；`MatcherGroup` 做匹配分组；状态带 `trusted_hash` / `trusted_content_hash`；输出支持 `continue_processing`、`stop_reason`、`suppress_output`、`system_message`、`additional_context`、`block_reason`、`updated_input`、权限 `allow/deny`；`PreToolUse` 可更新输入或阻断 | 事件分类与 matcher 分组；信任哈希；结构化输出（附加上下文 / 阻断原因 / 更新输入）；`PreToolUse` 更新输入必须重新走审批 |
| Crush | `internal/hooks/events.go` 定义 13 个事件（含 `PostToolUseFailure`、`PermissionRequest/Result`、`TurnStart/End`、`StopFailure`、`Interrupt`、`PreCompact/PostCompact`）；工具事件才带 matcher；`PreToolUse` 可 allow/deny/halt/rewrite/add context；事件名大小写与 snake_case 归一化 | 失败路径与权限结果也要有 Hook；Hook 事件名归一化；Hook 只做阻断/附加上下文，不替代审批 |
| Gemini CLI | `hooks/types.ts` 定义 11 个事件（含 `BeforeAgent/AfterAgent`、`BeforeModel/AfterModel`、`BeforeToolSelection`、`Notification`、`PreCompress`）；支持 matcher、`sequential`、`timeout`、`command`/`runtime` 两种处理器、环境变量与 `ConfigSource` 优先级；`BeforeModel` 可修改 LLM 请求、`BeforeToolSelection` 可修改工具配置 | 每 Hook 超时与串行/并行；Hook 来源优先级；模型请求级 Hook（只允许附加上下文/阻断，不改稳定前缀） |
| Goose | `hooks/mod.rs` 按 Open Plugins hooks 规范实现 12 个事件，`hooks.json` 用正则 matcher，命令型 Hook 默认 30s 超时，JSON 经 stdin 传入，未知事件忽略 | 配置文件驱动的 matcher 与默认超时；未知事件显式忽略而非报错 |
| oh-my-pi | `extensibility/hooks/types.ts` 与 `shared-events` 覆盖 Agent/Session/Turn 生命周期、`SessionBeforeSwitch/Branch/Tree/Compact`、`AutoCompaction/AutoRetry`、`ToolCall/ToolResult`、`TodoReminder`、`TtsrTriggered` 等；Hook 可请求受限 UI（select/confirm/input/notify），不能接管编辑器；另有 TTSR 流式规则：正则/AST/judged 条件命中时中断流、注入规则并从同点重试，注入在压缩后保留 | 会话树/分支/压缩前事件；Hook 与 TTSR 分层（TTSR 是流式纠偏，不是审批）；注入内容跨压缩保留 |

**Vela 现状**：`v0.1.1012` 只规划了 `PreToolUse / PostToolUse / SessionEnd / PreCompact / PostCompact` 五个事件，且是单行命令 ≤8 KiB。本调研建议把事件面扩到全生命周期，但保留 Vela 红线：**Hook 不是权限判定**（只能阻断/附加上下文；`PreToolUse` 改写入参必须重新审批）；未信任仓库一律冻结；不引入新运行时。

### 2.3 SubAgent 与多代理

| 项目 | 已核验机制 | Vela 可吸收点 |
| :--- | :--- | :--- |
| Codex | `multi_agents_v1` 命名空间：`spawn_agent`（`agent_type`、模型覆盖、`environment_ids`）、`wait_agent`（默认/最小/最大超时）；v2 增加 `send_message`、`followup_task`、`list_agents`、`interrupt_agent`、`close_agent`、`resume_agent`；子 Agent 默认继承父模型；有 Agent 角色、消息板、父子完成通知与 `SubagentStart/Stop` Hook | 完整生命周期工具；角色与模型覆盖；默认继承父模型；父子消息与状态通知 |
| Goose | 子 Agent 是独立 Session，绑定 Recipe（`max_turns`、provider、model、extension 选择）；前台/后台运行器；取消令牌；默认 5 分钟超时；Manual/Smart 模式下禁用 | 角色配置持久化（max turns、模型、工具集）；超时与取消；权限模式联动 |
| Crush | `agent_dispatch`（prompt、label、`access: read \| write`、模型/provider/reasoning 覆盖）、`agent_send`（可重启已完成子 Agent、切换模型）、`agent_stop`（记录原因）；计划模式派生只读子 Agent；重启后按 provider 重新水化 | 访问级别（只读/读写）；label 与状态；重启恢复；计划模式只读子 Agent |
| Gemini CLI | `LocalAgentDefinition` 独立配置 prompt/model/run/tool，`workspaceDirectories` 只扩展该子 Agent 工作区；终止原因 `GOAL / TIMEOUT / MAX_TURNS / ABORTED / ERROR`；活动事件与进度状态；本地/远程协议；策略规则可按 `subagent` 名匹配 | 最大轮次/超时终止原因；子 Agent 工作区隔离；策略按子 Agent 匹配 |
| OpenCode | `Agent.Info` 有 `mode: subagent \| primary \| all`、`hidden`、`model`、`instructions`、`steps`、`permissions`；子会话挂在父会话下；TUI 跟踪子 Agent 状态与阻塞项（权限/表单） | 主 Agent / 子 Agent 模式区分；子会话父子关系；阻塞项可视化 |
| oh-my-pi | `task/`：角色定义来自 `~/.omp/agent/agents/*.md`、`.omp/agents/*.md` 与内置；父角色 `spawns` 白名单、最大递归深度与自递归防护；只读判定为「工具集非空且全部在只读白名单」，未知工具按非只读处理；每调用模型覆盖需 operator 预批准且不可自动替换；支持结构化输出 schema 与 `agent://<id>/<field>` 路径读取；`isolated` 在 `~/.omp/wt/` 建隔离沙箱并写所有权标记（PID + 启动 token，Windows 无 token 时仅 PID）；批量 `wake: each \| all`、`steps` 分阶段、IR 式 steering、持久化 revive、Agent Hub 查看/接管/终止、prompt-cache fanout | 角色文件与 spawn 白名单；只读 fail-safe；模型覆盖需预批准；结构化结果路径；沙箱所有权标记；批量唤醒与接管 |

**Vela 现状**：`v0.1.1013` 只有单个 `subagent_run` 工具 + 事件回传 + 并发 3。需要补齐生命周期、角色文件、访问级别、模型覆盖、超时/最大轮次与父子会话关系；`v0.1.1014` 在此基础上做团队协作与消息板。

### 2.4 Skill 系统

**公开规范**（[Agent Skills](https://agentskills.io/specification)）：技能是含 `SKILL.md` 的目录；frontmatter `name` ≤64 字符（小写字母/数字/连字符、不以连字符开头结尾、不与父目录冲突）、`description` ≤1024、可选 `license` / `compatibility`（≤500）/ `metadata` / `allowed-tools`（实验）；可选 `scripts/`、`references/`、`assets/`；**渐进披露**：启动只注入 name/description（约 100 token），激活时才加载正文（建议 <5000 token），资源按需读取；正文建议 <500 行。

| 项目 | 已核验机制 | Vela 可吸收点 |
| :--- | :--- | :--- |
| Codex | 每 turn 在沙箱内发现宿主 Skill 快照；检测隐式 Skill 调用；插件 Skill 根目录；记录调用来源与类型 | 每 turn 技能快照与沙箱边界；隐式调用检测；调用来源统计 |
| Goose | `.agents/skills`（全局/项目）发现、frontmatter 解析、支持文件读写、内置 Skill、`/skill` 斜杠命令 | 全局/项目双作用域；支持文件；斜杠命令显式触发 |
| Crush | 直接实现 Agent Skills 规范；校验 name/description/compatibility 长度；`user-invocable` 与 `disable-model-invocation`；发现状态（正常/错误）可观测；启用/禁用与覆盖 | 严格校验与错误可见；自动触发开关；启用/禁用 |
| Gemini CLI | `skills install/link/enable/disable/uninstall/list` 命令；`SkillCommandLoader`；技能抽取 Agent | 安装/启用/禁用命令面；技能管理状态 |
| Pi | 启动时只把 name/description/path 放进 System Prompt，正文按需读取；`/skill:name` 强制触发；`disable-model-invocation`；项目 Skill 受仓库信任门禁 | 渐进披露；显式触发；未信任仓库冻结 |
| oh-my-pi | `autolearn/managed-skills.ts`：自动沉淀技能写入隔离目录 `~/.omp/agent/managed-skills`，永不触碰用户手写技能；名称严格白名单、正文 64 KB 上限；生成 description 清洗控制/格式字符、`<`、反引号与围栏，防止撑破 `<skills>` 列表注入指令；`x-omp-provenance` 记录生成工具、时间、来源会话/项目（上限 20）；`learn` / `manage_skill` 工具；同时发现 `.claude` / `.codex` / `.opencode` / `.agents` 项目配置 | 托管技能隔离与提示注入清洗；provenance；项目输入发现面 |

**Vela 现状**：`v0.1.1011` 只规划 `~/.vela/skills/` 真相源、启动装载、信任与 `/skills` 列表。需要按规范补齐 frontmatter 校验、支持文件、渐进披露、显式/隐式触发与调用统计；`v0.1.1016` 负责映射到 `.agents/skills/` 与 `.claude/skills/`，`v0.1.1017` 消费调用统计做蒸馏。

### 2.5 上下文压缩与工具输出预算

| 项目 | 已核验机制 | Vela 可吸收点 |
| :--- | :--- | :--- |
| Codex | 压缩带 token 预算；保留待处理输入与部分工具输出；`PreCompact/PostCompact` Hook；压缩世界状态快照；记录触发/策略/状态分析事件 | 压缩前后保留工作集与工具输出；压缩账本；Pre/PostCompact Hook |
| Goose | 自动压缩阈值 `min(80% 上下文, 225,000 token)`；手动 `/compact`；超限策略 `summarize / truncate / clear / prompt`；旧工具输出后台摘要，保留近期全量；工具对摘要 | 阈值与上限双约束；旧工具输出摘要；可配置超限策略 |
| Crush | 压缩策略保留最近约 20k token、至少 2 个用户 turn；tail 预算按窗口 15%（最小 4096，配置上限 25%），且不超过被压缩记录的 50%；checkpoint 输出 token 上下限；压缩账本落 SQLite；`prune` 与 checkpoint | tail 预算公式与上限；压缩账本持久化；checkpoint 输出预算 |
| Gemini CLI | 压缩阈值 0.5；保护最近 3 个工具轮次全量；旧工具响应超过 2 KB 折叠为摘要，检索类工具（read/grep/glob 等）豁免折叠；截断输出落盘并给出文件路径；上下文管线含历史截断、滚动摘要、状态快照、工具输出遮蔽、blob 降级 | 检索类工具豁免折叠；超限输出落盘 + 路径回执；最近轮次保护；上下文管线分层 |
| OpenCode | 触发原因 `auto / overflow / manual`；默认预留 15%（至少 16k）buffer；`keep` 保留最近原文 token；支持后台预计算摘要；overflow 由 provider 拒绝触发 | overflow 触发；后台预计算（不阻塞主 turn）；保留原文预算 |
| DeepAgents | summarization 中间件、工具输出落盘、消息淘汰、blob 卸载、overflow 裁剪、prompt caching、工具披露 | 工具输出落盘与溢出裁剪；消息淘汰策略 |
| Pi | 压缩时记录读/改文件列表；分支摘要；append-only session 条目 | 压缩保留文件操作清单；分支摘要 |
| oh-my-pi | `packages/agent/src/compaction/`：`pruning.ts` 裁剪旧工具输出（`protectTokens: 40_000`、`minimumSavings: 20_000`、skill 读取与 spill 恢复受保护、prompt-cache lookback 守卫、supersede 优先裁剪）；`shake.ts` 按相关性渐进压缩（死重消除 → 结构压缩 → 低相关整段消除 → `(toolCall, toolResult)` 成对折叠，`protectTokens: 16_000`）；`idle.ts` 记录 `idle-timer / cold-resume / model-switch` 触发；`snapcompact` 把丢弃历史渲染成 PNG 帧给视觉模型读取（本地确定性、无 LLM 调用、按 provider 选字形与帧尺寸） | 工具输出裁剪预算与 prompt-cache 守卫；按相关性渐进压缩；压缩触发原因可观测；snapcompact 仅作远期实验参考 |

**Vela 现状**：`agent-kernel` 已有 80% / 768 KiB 触发、summary/truncate 降级、单 turn 最多一次自动压缩、`kernel.compacted` 与 token 曲线。缺口是旧工具输出裁剪/落盘、检索类豁免、压缩账本、overflow 触发与会话分支；归 [v0.1.1022](roadmap/v0.1.1022.md)。

### 2.6 计划模式、待办与循环检测

| 项目 | 已核验机制 | Vela 可吸收点 |
| :--- | :--- | :--- |
| Crush | 计划模式派生只读子 Agent；计划持久化；`todos` 工具；`loop_detection.go` 在最近 10 步窗口内统计工具调用签名，同一签名（tool name + input + output 的 SHA-256）出现 >5 次即判定循环；另有 refusal retry 与 request guard | 只读计划模式；待办持久化；重复工具调用签名检测 |
| Gemini CLI | `ApprovalMode.PLAN` 与 `ExitPlanModeDialog`；计划模式测试 | 计划模式作为独立权限档位，退出后恢复写权限审批 |
| Goose | `todo` 平台扩展；重试/思考恢复状态机 | 待办工具与重试恢复 |
| DeepAgents | 测试与示例展示 `write_todos` 待办中间件与 planning skill；子 Agent 隔离上下文 | 待办清单进入事件/文件而非稳定前缀 |
| mini-swe-agent | 约 100 行线性循环，完全线性历史，单次 bash 动作 | 保持内核循环简单、事件可重放；复杂策略放外围 |
| oh-my-pi | 计划模式：`plan-mode/state.ts`、`plan-mode-guard.ts` 只允许写 `local://` 产物沙箱，工作树写入/重命名/删除直接拒绝；计划文件 `local://<slug>-plan.md` 经 `propose` 工具提交审批；`plan-protection.ts` 让计划读取在压缩中受保护；`plan-handoff.ts` 只把已批准计划交给子 Agent。循环防护：`tool-call-loop-guard.ts` 跨轮检测重复工具调用（规范化参数、豁免工具、未解析工具调用），先注入纠正，忽略则中止；`tool-input-loop.ts` 检测流式工具入参的行循环（周期 ≤8、重复 ≥16、行数 ≥1024 或字符 ≥64k）；`stream-guards.ts` 对非法流式编辑预览中止并限制恢复次数；`advisor/loop-guard.ts` 复用同一套设置约束第二模型 | 计划模式只读沙箱与审批门；计划跨压缩保护与 handoff；重复工具调用先纠偏后中止；流式输入循环检测；流式编辑预览守卫 |

**Vela 现状**：内核没有计划模式与 `todo` 工具；`v0.1.1018` 的 LoopGuard 是图级熔断，不覆盖单 turn 内的重复工具调用/报错回声。归 [v0.1.1022](roadmap/v0.1.1022.md)。

### 2.7 会话分支、回退与导入导出

| 项目 | 已核验机制 | Vela 可吸收点 |
| :--- | :--- | :--- |
| Pi | append-only session entries；`branch()` 与 `branchWithSummary()`；`CompactionEntry`、`BranchSummaryEntry`；fork/clone 与父会话路径；会话导出 | 从任一事件/检查点分叉；分支摘要；导出/导入 |
| Goose | ACP `fork_session`；会话导入格式（Claude Code / Codex / Pi）；会话搜索 | 会话分叉与跨格式导入导出（仅本地） |
| Gemini CLI | checkpointing、rewind、会话浏览 | 回退到检查点；回退前确认与现场保留 |
| OpenCode | 父子会话、会话链接、输入收件箱、上下文快照 | 父子会话关系与输入排队 |
| oh-my-pi | `checkpoint` / `rewind` 工具对：checkpoint 标记对话边界，rewind 在 turn 结束后用 `branchWithSummary` 剪掉探索上下文并保留一份报告（不恢复文件/进程）；恢复/切换/树导航时重建 checkpoint 状态；会话支持 export/share/fork/resume 与 conversation tree | 探索性上下文折叠为报告；回退只改上下文不改 Git 真相源；分支摘要可恢复 |

**Vela 现状**：已有 `events.seq`、checkpoint-rollback、任务归档与 `sleep/wake`，但没有会话分叉/回退与导出。归 [v0.1.1022](roadmap/v0.1.1022.md)；跨 Agent 交接仍归 [v0.1.1016](roadmap/v0.1.1016.md)。

## 三、不采用与硬约束

1. **不复用代码/运行时**：Codex/Goose/OpenCode 的 Rust crate 是应用内 workspace 成员（OpenCode `packages/cli-rs` 明确 `publish = false`），未提供稳定库 API；Crush 为 Go 且 FSL 许可；Gemini CLI/Pi/oh-my-pi 需 Node 或 Bun（oh-my-pi 的 Rust 部分是 N-API addon，不是独立库）；DeepAgents/mini-swe-agent 需 Python。均与 `AGENTS.md §1` 技术栈锁定冲突。
2. **不替换 ACP 层**：外部 harness 不提供 Vela 的审批分表、`events.seq`、Git 真相源与 Job Object 语义。
3. **不引入 Node/Go/Python 常驻进程**；不引入外部 harness 的沙箱实现作为默认执行环境（Codex `windows-sandbox-rs` 仅作机制参考，任何沙箱接入需单独评审）。
4. **不复制无许可证内容**：`anthropics/skills` 无许可证文件，只引用公开 Agent Skills 规范，不复制示例与脚本。
5. **审批红线不变**：Hook、AI 评审、Skill `allowed-tools`、TTSR 注入与 advisor 提示都不能替代 `operator_policies` / `session_grants` 的显式裁决；`Ask`/`Deny` 必须透传规则名与原因。oh-my-pi 的 `yolo` 默认与 Vela 安全默认相反，不照搬。
6. **固定 SHA**：任何后续深入对照都以本表 HEAD SHA 为准；开工前按 `AGENTS.md §3.6` 重新检索并更新评估。

## 四、版本落位

| 版本 | 吸收内容 | 主要参考 |
| :--- | :--- | :--- |
| [v0.1.1011](roadmap/v0.1.1011.md) | Skill 渐进披露、支持文件、frontmatter 校验、显式/隐式触发、启用/禁用/信任与调用统计；记忆检索与写入策略 | Agent Skills 规范、Codex、Crush、Pi、Goose、oh-my-pi |
| [v0.1.1012](roadmap/v0.1.1012.md) | Hook 全生命周期事件、matcher、超时、失败策略、结构化输出、信任哈希与来源优先级 | Codex、Crush、Gemini CLI、Goose、oh-my-pi |
| [v0.1.1013](roadmap/v0.1.1013.md) | SubAgent 生命周期（spawn/send/wait/stop/list/resume）、角色文件与 spawn 白名单、只读 fail-safe、模型覆盖预批准、结构化结果路径、沙箱所有权标记、父子会话与通知 | Codex、Crush、Goose、Gemini CLI、OpenCode、oh-my-pi |
| [v0.1.1014](roadmap/v0.1.1014.md) | 团队角色与消息板、`agent://` 结果寻址与 `wait`、按子 Agent/MCP server/参数的权限规则、能力 tier 授权缓存、命令前缀/ AST 执行策略、无人值守规则、Windows 路径大小写、MCP 写工具身份与自审批封堵 | Codex、OpenCode、Gemini CLI、Goose、Crush、oh-my-pi |
| [v0.1.1015](roadmap/v0.1.1015.md) | Worktree/隔离沙箱所有权标记与孤儿清理，避免误删活跃进程沙箱 | oh-my-pi |
| [v0.1.1016](roadmap/v0.1.1016.md) | Skill 双作用域映射、启用/禁用与覆盖、版本/来源/信任回读；Handoff 保留上下文、检查点与未决审批 | Agent Skills 规范、Goose、Pi、oh-my-pi |
| [v0.1.1017](roadmap/v0.1.1017.md) | 托管技能隔离目录、生成描述清洗与 provenance | oh-my-pi |
| [v0.1.1018](roadmap/v0.1.1018.md) | 图节点复用 1011/1012 的上下文与 Hook；图级 LoopGuard 与内核级循环检测互补 | Crush、Codex、oh-my-pi |
| [v0.1.1022](roadmap/v0.1.1022.md) | 计划模式与审批门、待办清单、上下文预算/裁剪/压缩账本、循环与流式输入检测、TTSR 流式纠偏、可选 advisor、会话 checkpoint/rewind/分支/导出导入 | Crush、Gemini CLI、Goose、Codex、OpenCode、Pi、DeepAgents、mini-swe-agent、oh-my-pi |

## 五、未决问题

- 命令前缀执行策略（Codex `execpolicy`）是否作为 `operator_policies` 的新规则类型，还是独立表？需在 `v0.1.1014` 的 change `design.md` 中定案，禁止静默改写全局策略。
- 计划模式与 `todo` 的持久化位置：任务事件流 vs 工作区 `progress.md`。倾向事件流 + 可导出 Markdown，避免新增第二真相源。
- 上下文压缩账本是否复用现有 `kernel.compacted` 事件扩展字段，还是新增独立表？需保持「不新增事件类型」的既有约束并评估查询成本。
- 会话分叉是否需要复制 Worktree；当前倾向只分叉事件/上下文，Worktree 仍按任务绑定 Git 真相源，避免两套工作树状态。
- `snapcompact`（把丢弃历史渲染成图片帧）只作为远期实验参考：Vela 不默认假设模型具备可靠的视觉上下文读取能力，且图片计费/兼容性需单独评估，不进入 1022 默认路径。
- oh-my-pi 的 `always-ask-cached` 与 `approval-cache.db` 提供「跨会话记住授权」的做法，但 Vela 现有约束是审批响应只写 `session_grants`；是否允许项目级持久授权需在 1014 的 `design.md` 中单独评审，不能静默改写 `operator_policies`。
