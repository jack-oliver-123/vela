# skill-distribution Specification

## Purpose
TBD - created by archiving change v0-1-1007-agent-tooling. Update Purpose after archive.
## Requirements
### Requirement: 内置 Skill 真相源

Vela SHALL 在 `~/.vela/skills/vela/` 生成内置 `SKILL.md`，头部 MUST 记录 `version`、`source`、`trust` 三项；不得自动推送到 `.agents/skills/` 或 `.claude/skills/`。

#### Scenario: 回读元数据

- **WHEN** 用户读取 `~/.vela/skills/vela/SKILL.md`
- **THEN** 头部含 Vela 版本号、来源 `generated` 与信任状态

#### Scenario: 不覆盖用户内容

- **WHEN** `~/.vela/skills/vela/SKILL.md` 存在且头部没有 `generated` 标记
- **THEN** 生成过程拒绝覆盖并报错，不静默丢弃用户修改

#### Scenario: 不自动安装到外部 Agent

- **WHEN** Vela 生成内置 Skill
- **THEN** 不在 `.agents/skills/` 或 `.claude/skills/` 创建或覆盖任何文件

### Requirement: Skill 内容范围

生成的 `SKILL.md` SHALL 只列出 6 个已注册的只读工具及其调用约定，MUST NOT 描述或暗示 `prompt_send`、`approval_decide`、`commit_create` 等未开放工具。

#### Scenario: 工具清单一致

- **WHEN** 外部 Agent 读取 Skill 并按其中说明调用工具
- **THEN** 所有列出的工具都在 `tools/list` 中，且调用成功走只读路径

