# memory-and-cost Specification

## Purpose
TBD - created by archiving change v0-1-1005-wsl-quality. Update Purpose after archive.
## Requirements
### Requirement: Markdown-first 记忆

系统 SHALL 以 Markdown 维护个人与项目两层记忆，并支持按会话开关；记忆内容 MUST 以文件形式可读可编辑。

#### Scenario: 关闭记忆不注入

- **WHEN** 用户在会话中关闭记忆
- **THEN** 该会话不注入任何记忆条目，文件本身不被修改

### Requirement: 成本账本与未知区分

系统 SHALL 记录 Token 用量与已知费用；缺少单价时 MUST 显示「费用未知」，不得与零混淆。

#### Scenario: 未配置单价

- **WHEN** 未提供 `VELA_USD_PER_MILLION` 单价
- **THEN** 费用显示为未知，Token 用量照常记录

### Requirement: Today 汇总

`Today` SHALL 汇总当日产出、审批与定时结果，并按日期边界正确切分。

#### Scenario: 跨日边界

- **WHEN** 查询日期边界附近的产出
- **THEN** 条目归属到正确日期，不重复不丢失

