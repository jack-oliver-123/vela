# verification Specification

## Purpose
TBD - created by archiving change v0-1-1002-web-closure. Update Purpose after archive.
## Requirements
### Requirement: 两档验收与路径过滤

系统 SHALL 提供 `fast` 与 `full` 两档验收，并按变更路径用 `when` 过滤要执行的步骤，回显流式日志、退出码与结果。

#### Scenario: 只跑受影响的验收

- **WHEN** 变更只涉及前端文件且配置对后端步骤设置了 `when`
- **THEN** 后端步骤被跳过并说明原因，前端步骤真实执行

#### Scenario: 验收失败可诊断

- **WHEN** 验收命令以非零码退出
- **THEN** 界面显示退出码与原始输出，可直接定位失败命令

### Requirement: 失败摘要回喂自愈

验收失败后系统 SHALL 允许把失败摘要回喂当前 Agent 并复验，最多一次；每轮 MUST 保留原始日志、退出码与重试原因。

#### Scenario: 复验成功

- **WHEN** 首轮验收失败且用户点击回喂
- **THEN** Agent 收到失败摘要，复验结果与两轮日志都保留

#### Scenario: 钩子变更中止复验

- **WHEN** 复验期间仓库配置或钩子发生变更
- **THEN** 复验中止并说明原因，不静默继续

### Requirement: 路径筛选与证据目录

验收 SHALL 支持 `when` 路径筛选，并向步骤暴露 `${VELA_ARTIFACTS_DIR}` 作为证据输出目录。

#### Scenario: 证据写入受控目录

- **WHEN** 验收步骤写入 `${VELA_ARTIFACTS_DIR}`
- **THEN** 产物出现在证据画布中，写入目录之外被拒绝


### Requirement: 验收输出收集有界，停止不被后代管道挂住

验收进程退出、超时或被停止后，系统 SHALL 只在有界宽限期内继续收集其 stdout/stderr；后台后代持有输出管道时，系统 MUST 在宽限期后分离读线程并以截断日志结算，MUST NOT 无条件 join 读线程。单次输出排空 MUST 有块数上限，进程或后代持续高速输出时系统仍 MUST 定期检查超时、取消与宽限截止，MUST NOT 被持续输出拖在排空循环里。终止验收进程后的等待同样 MUST 有界：宽限内未退出则强制终止，再未退出则放弃等待并在日志中说明，停止操作 MUST NOT 被永久挂住。

#### Scenario: 后代持有管道时验收仍结算

- **WHEN** 验收命令已退出，但其后台后代仍持有 stdout/stderr 管道不关闭
- **THEN** 系统在宽限期后按命令自身退出状态结算，日志保留已收集输出并注明管道未关闭、日志已截断

#### Scenario: 后代持续输出时验收仍结算

- **WHEN** 验收命令已退出，但其后台后代仍持有 stdout 管道并持续高速写入
- **THEN** 系统在宽限期后按命令自身退出状态结算，日志注明管道未关闭、日志已截断，不被持续输出挂住

#### Scenario: 超时或停止后进程拒绝退出

- **WHEN** 验收超时或被停止，终止后进程在宽限内仍未退出
- **THEN** 系统强制终止并有界等待，仍未退出时放弃等待并在日志中说明，停止操作返回

### Requirement: 验收状态展示与 core 对齐，不假绿

界面与交付摘要 SHALL 识别 core 的全部验收状态（running/passed/failed/skipped/timeout/cancelled）；只有 passed SHALL 显示为成功（绿色），timeout MUST 显示为失败类，cancelled/skipped/未知状态 MUST NOT 显示为成功。交付摘要 MUST 单独计数 timeout 与 cancelled，不得并入「其他」掩盖。

#### Scenario: 超时步骤不显示绿勾

- **WHEN** 验收步骤状态为 timeout 且无退出码
- **THEN** 聊天验收行显示超时且为失败类样式，交付摘要单独计入超时项

#### Scenario: 取消步骤不计入其他

- **WHEN** 最近一次验收含 cancelled 步骤
- **THEN** 交付摘要单独计入已取消项，验收行不显示成功
