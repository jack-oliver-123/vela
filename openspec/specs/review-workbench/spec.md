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

### Requirement: Diff 解析区分文件头与 hunk 内容行并解码引号路径

Diff 解析 SHALL 按 hunk 状态机（`@@` 头声明的旧/新行数）区分文件头与内容行：hunk 内的 `+++`/`---` 开头行是新增/删除内容（内容以 `++`/`--` 开头），MUST 计入行号递增；hunk 外的 `--- `/`+++ ` 才是文件头，不带行号。`\ No newline at end of file` 哨兵 MUST NOT 消耗行号。Git 引号路径（如 `"b/tab\tfile"`、八进制转义的 UTF-8 字节）SHALL 解码为真实文件名后再显示与筛选，MUST NOT 只剥引号把转义文本当文件名。

#### Scenario: 新增内容以 ++ 开头

- **WHEN** hunk 内出现 `+++ b/fake` 新增行与 `--- a/fake` 删除行
- **THEN** 两行分别按新增/删除显示并占用新/旧行号，后续上下文行行号不偏移；下一文件的 `--- `/`+++ ` 头仍按文件头处理

#### Scenario: 文件名含制表符或非 ASCII 字符

- **WHEN** Git 把路径输出为 `"b/tab\tfile"` 或八进制转义形式
- **THEN** 文件列表与筛选使用解码后的真实文件名，而不是带 `\t` 等转义文本的名字
