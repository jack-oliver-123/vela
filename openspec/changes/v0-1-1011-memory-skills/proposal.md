## Why

开启记忆后，两种引擎都会收到两份完整索引。用户需要只发送相关条目、在写入前确认建议，并决定哪些技能可以在当前仓库使用。

## What Changes

- 以本轮原文检索项目和个人 Markdown，保留来源、冲突保护与容量提示。建议由用户编辑确认。
- 从 Vela 用户目录发现技能，按仓库授权内容。内置模型按需读取，用户可显式触发、撤信并反馈。
- 用户预览并确认后向单个外部用户目录复制，保留既有 Vela 模板的生成保护。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `memory-and-cost` 负责双层检索、容量与确认写入。
- `agent-kernel` 负责请求隔离、压缩和技能生命周期。
- `tool-system` 负责命令、工具矩阵与预览。
- `builtin-kernel-tools` 负责权限裁决和中断。
- `skill-distribution` 负责内容授权与用户安装。
- `event-stream` 负责反馈、警告与候选重放。

## Impact

影响 Core、Local/WSL 桥接、桌面设置和对话。新增技能设置表，记忆继续使用原有 Markdown 路径。保留 1007 默认六只读及显式启用的 `prompt_send`。

## 未覆盖 / 未核验

- 自动化、Windows WebView2、真实 Codex ACP 和 Claude ACP 分开验收，结果见 tasks.md。未通过的项目保留未勾选。
- 不开放外部安装接口（1014），不做持续映射与按 Agent 覆盖（1016），不做自动蒸馏（1017）。
- 无法撤回已发出的请求、既有历史或外部副本。相同系统用户主动读取文件不在隔离承诺内。
