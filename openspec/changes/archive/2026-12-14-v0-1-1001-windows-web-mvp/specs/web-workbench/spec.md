## ADDED Requirements

### Requirement: 单侧栏与内联工具折叠

工作台 SHALL 采用单侧栏可收起布局，工具调用 MUST 以无边框内联折叠行呈现，遵循 `DESIGN.md` 的语义变量与禁忌表。

#### Scenario: 工具调用折叠呈现

- **WHEN** 转录中出现工具调用
- **THEN** 以无边框内联灰字折叠行呈现，展开后显示详情

### Requirement: 审批卡与基础 Diff 视图

工作台 SHALL 提供审批卡（含规则名与原因、允许与拒绝）与基础 Diff 视图。

#### Scenario: 审批卡可操作

- **WHEN** 出现待审批项
- **THEN** 卡片显示规则名与原因，允许与拒绝均可点击并生效

### Requirement: 浏览器授权使用一次性引导码

浏览器授权 SHALL 使用一次性引导码换取 Token，Token MUST NOT 出现在 URL、`localStorage`、`sessionStorage` 或 Cookie 中。

#### Scenario: 授权后 Token 不落浏览器存储

- **WHEN** 浏览器完成授权并加载工作台
- **THEN** Token 只保存在内存，URL 与浏览器存储中均无 Token
