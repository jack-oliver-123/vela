## ADDED Requirements

### Requirement: 两档验收与路径过滤

系统 SHALL 提供 `fast` 与 `full` 两档验收，并按变更路径用 `when` 过滤要执行的步骤，回显流式日志、退出码与结果。

#### Scenario: 只跑受影响的验收

- **WHEN** 变更只涉及前端文件且配置对后端步骤设置了 `when`
- **THEN** 后端步骤被跳过并说明原因，前端步骤真实执行

#### Scenario: 验收失败可诊断

- **WHEN** 验收命令以非零码退出
- **THEN** 界面显示退出码与原始输出，可直接定位失败命令
