# web-workbench Specification

## Purpose
浏览器工作台的布局与交互契约。**已冻结**：仅描述 v0.1.1001–1002 的 Web 行为，v0.1.1003 起桌面运行链由 `native-desktop-shell` 承接，本能力不再演进。
## Requirements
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

### Requirement: Web 发布入口与渲染性能

系统 SHALL 提供可复用的 `apps/web` 构建产物与本机发布入口；长转录 MUST 使用虚拟滚动与贴底策略，消息按帧合批。

#### Scenario: 五路流式输出保持流畅

- **WHEN** 5 个任务各以约 50 events/s 流式输出并切换 2,000 行 Diff
- **THEN** 实测帧率不低于 55fps，交互响应不因流式输出退化

