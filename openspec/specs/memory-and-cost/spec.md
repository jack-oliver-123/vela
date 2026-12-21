# memory-and-cost Specification

## Purpose
TBD - created by archiving change v0-1-1005-wsl-quality. Update Purpose after archive.
## Requirements
### Requirement: Markdown-first 记忆

系统 SHALL 以 Markdown 维护个人与项目两层记忆，并支持按会话开关；记忆内容 MUST 以文件形式可读可编辑。

#### Scenario: 关闭记忆不注入

- **WHEN** 用户在会话中关闭记忆
- **THEN** 该会话不注入任何记忆条目，文件本身不被修改

### Requirement: 记忆编辑作用域隔离

设置页记忆编辑器 SHALL 把文本与保存期望值绑定到当前作用域（会话/项目）；后台刷新 MUST NOT 覆盖未保存的编辑；切换作用域、加载中或加载失败时 MUST 禁止保存，旧作用域文本 MUST NOT 写入新作用域；记忆开关写入失败 MUST 回滚界面状态。

#### Scenario: 编辑中后台刷新

- **WHEN** 用户在设置页编辑记忆且尚未保存，后台状态刷新重建任务对象
- **THEN** 编辑文本与保存期望值保持不变，不被重新加载覆盖

#### Scenario: 切换作用域后立即保存

- **WHEN** 用户切换会话/项目记忆作用域，新作用域尚未加载完成或加载失败
- **THEN** 保存被禁用，旧作用域文本不会写入新作用域；切回原作用域时未保存草稿仍在

#### Scenario: 记忆开关写入失败

- **WHEN** 用户切换会话记忆开关且后端写入失败
- **THEN** 开关界面状态回滚到切换前的值并显示错误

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

