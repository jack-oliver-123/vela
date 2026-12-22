# interactive-terminal Specification

## Purpose
TBD - created by archiving change v0-1-1004-native-multitask. Update Purpose after archive.
## Requirements
### Requirement: 专注态交互终端

专注态 SHALL 提供可交互终端抽屉，与只读 Shell 输出分离；终端子进程 MUST 仍由 Job Object 托管。

#### Scenario: 终端进程随任务回收

- **WHEN** 在终端抽屉中启动一个长命令后停止任务
- **THEN** 终端子进程随任务一起被回收，端口释放

### Requirement: 终端文本输入多行与控制字符防护

终端抽屉的文本输入（键入、粘贴、拖拽、IME 提交）SHALL 在发送前统一校验：含换行（CR/LF）的多行文本与含控制字符（制表符除外）的文本 MUST 被拒绝发送并提示用户，不得逐行执行或注入转义序列。键盘生成的控制序列（Ctrl+C、回车、光标键等）不经此校验，SHALL 保持即时转发。

#### Scenario: 拖入多行文本被拒绝

- **WHEN** 用户把多行文本拖入终端输入区
- **THEN** 文本不发送到终端，界面提示逐行粘贴或输入，命令不逐行执行

#### Scenario: 粘贴与 IME 提交同样受校验

- **WHEN** 用户粘贴多行文本，或 IME 提交的文本含换行/控制字符
- **THEN** 文本不发送到终端并显示拒绝提示

#### Scenario: 单行文本与键盘控制不受影响

- **WHEN** 用户粘贴或键入单行命令，并按 Ctrl+C、回车或光标键
- **THEN** 单行文本正常发送，键盘控制序列即时转发
