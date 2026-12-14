# review-workbench Specification

## Purpose
TBD - created by archiving change v0-1-1002-web-closure. Update Purpose after archive.
## Requirements
### Requirement: Diff 文件树与大文件按需加载

工作台 SHALL 以文件树呈现 Diff，大文件 MUST 按需加载，缓存后再次打开不应重新读取 Git。

#### Scenario: 打开两千行 Diff

- **WHEN** 打开包含 2,000 行改动的 Diff
- **THEN** 文件树可见，内容按需加载，缓存后二次打开明显更快

### Requirement: 行级批注打包为单条提示词

系统 SHALL 支持暂存行级批注，并把多条批注合并成一条提示词回传给当前 Agent。

#### Scenario: 两条批注合并发送

- **WHEN** 用户在两处行级批注后点击发送
- **THEN** Agent 收到单条提示词，其中包含两处真实行号

### Requirement: 只读 Shell 面板与 IDE 跳转

`Shell` 面板 SHALL 只展示命令输出与日志，不提供交互式输入；工作台 SHALL 提供 `Open in IDE` 与复制路径。

#### Scenario: Shell 面板不可输入

- **WHEN** 用户在 `Shell` 面板尝试输入命令
- **THEN** 面板不接受输入，交互式终端按 v0.1.1004 交付

