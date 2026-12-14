## ADDED Requirements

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
