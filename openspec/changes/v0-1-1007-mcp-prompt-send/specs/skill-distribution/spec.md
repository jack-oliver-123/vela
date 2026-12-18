## MODIFIED Requirements

### Requirement: Skill 内容范围

生成的 `SKILL.md` SHALL 列出默认 6 个只读工具及其调用约定，并明确说明仅在显式启用 `vela-mcp.exe serve --allow-write` 时额外开放 `prompt_send`（含异步审批后通过 `approvals_list` 与 `events_query` 追踪结果的约定）；MUST NOT 描述或暗示 `approval_decide`、`commit_create` 等未开放工具。

#### Scenario: 工具清单一致

- **WHEN** 外部 Agent 按 Skill 说明在默认模式下调用列出的只读工具
- **THEN** 这 6 个工具均在 `tools/list` 中，且成功调用时均走只读路径

#### Scenario: 工具清单与模式说明一致

- **WHEN** 外部 Agent 读取 `~/.vela/skills/vela/SKILL.md`
- **THEN** 文档明确区分默认 6 个只读工具与 `--allow-write` 开启的 `prompt_send`，且与对应模式下的 `tools/list` 一致

#### Scenario: 不暴露未开放的 A3 工具

- **WHEN** Vela 生成内置 `SKILL.md`
- **THEN** 内容不包含 `approval_decide` 或 `commit_create` 的调用说明
