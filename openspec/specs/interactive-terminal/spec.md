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

### Requirement: 终端打开不阻塞核心且失败不留孤儿进程

终端打开 SHALL NOT 在持有工作区锁或终端表锁时等待 helper 启动响应；helper 首行启动响应的读取 MUST 有超时与长度上限。启动超时、响应超限/无效、进程编号超出 u32 范围、写打开事件失败或打开期间任务状态变化导致放弃插入时，系统 MUST 回收已启动的 helper 及其 shell，不得留下孤儿进程。终端对象被释放而未经正常关闭时 MUST 回收其子进程。

#### Scenario: helper 挂起不楔死核心操作

- **WHEN** helper 启动后迟迟不输出首行启动响应
- **THEN** 打开在超时后报错并回收 helper，期间 stop/archive/checkpoint 等操作不被终端打开阻塞

#### Scenario: 启动失败或竞态放弃不留孤儿

- **WHEN** helper 首行响应超限/无效、进程编号超出范围，或打开期间任务被归档/休眠、并发打开已先成功
- **THEN** 本次已启动的 helper 与 shell 被回收，不残留孤儿进程

### Requirement: 结构化帧异常回退纯文本快照并退避重试

终端抽屉读取结构化帧时，帧格式异常（颜色、行或 span 形状无效）SHALL 与未知版本、超限帧、帧命令不存在一致降级为纯文本快照，终端 MUST 保持可用，不得只显示读取错误。连续坏帧时结构化帧的重试 SHALL 指数退避并封顶，不得以正常轮询间隔无限重试同一坏帧；快照轮询保持正常间隔，帧恢复正常后退避计数 MUST 重置。真正的连接或命令错误（如终端未打开）MUST NOT 被误判为帧格式异常，仍 SHALL 作为读取错误呈现。

#### Scenario: 坏帧回退快照且终端可用

- **WHEN** 结构化帧的颜色、行或 span 形状无效
- **THEN** 界面改读纯文本快照并正常显示终端输出，不停留在读取错误状态

#### Scenario: 连续坏帧退避重试

- **WHEN** 结构化帧连续多次格式异常
- **THEN** 帧重试间隔逐次翻倍并封顶，快照继续按正常间隔刷新；帧恢复正常后恢复结构化渲染且退避重置

#### Scenario: 真实读取错误不被吞掉

- **WHEN** 读取终端时发生连接或命令错误（如终端未打开）
- **THEN** 界面显示读取错误，不将其当作帧格式异常静默降级
