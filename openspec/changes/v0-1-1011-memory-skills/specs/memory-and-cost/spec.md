## ADDED Requirements

### Requirement: 两层记忆按当前请求选择

Vela SHALL 在开启记忆的内置与 ACP 轮次中，仅以本轮用户原文检索项目与个人 Markdown 索引。项目层有正分命中时 MUST NOT 读取个人层正文；项目缺失、空、超限或无命中时才回退个人层。注入片段 MUST 带相对路径和 1 起始行号，最多 3 行，序列化尾段不超过 4096 字节，且 MUST 只出现在请求尾段。

#### Scenario: 项目命中优先于个人

- **WHEN** 项目索引含「编译用 cargo」、个人索引含「编译调优」，用户输入「编译」
- **THEN** 请求只出现项目第一行及来源，不出现个人索引正文

#### Scenario: 项目无命中时回退个人

- **WHEN** 项目索引无命中，个人索引第二行含「邮件偏好」，用户输入「邮件」
- **THEN** 请求只出现个人索引第二行及来源

#### Scenario: ACP 恢复不参与检索

- **WHEN** ACP 加载失败后把历史「编译」拼入请求，本轮用户输入「邮件」
- **THEN** 记忆尾段只取个人「邮件偏好」，历史文本不改变匹配结果

### Requirement: 记忆容量与候选确认

`memory_status` SHALL 按 UTF-8 字节报告字节数、非空行数与 `warning`/`oversized`。达到 12 KiB 时 MUST 提醒，超过 16 KiB 时 MUST NOT 读取正文。模型建议 MUST 只存进程内候选，事件与工具回执 MUST NOT 含建议正文；用户确认后 MUST 以工作区锁串行化追加到基线，冲突保留候选。

#### Scenario: 超限索引仍可诊断和对话

- **WHEN** 索引为 16385 字节并执行 `/memory` 或普通对话
- **THEN** 状态报告 `oversized` 与整理提示，命令和对话继续，正文不被读取

#### Scenario: 候选只有确认后落盘

- **WHEN** 模型提出建议，用户编辑后保存，且基线未变化
- **THEN** 编辑文本另起一行追加到记忆文件，写入一次 `memory.resolved {saved:true}`，事件不含建议正文
