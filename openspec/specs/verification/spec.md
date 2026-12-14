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

