# evidence-canvas Specification

## Purpose
TBD - created by archiving change v0-1-1005-wsl-quality. Update Purpose after archive.
## Requirements
### Requirement: 证据挂载与按轮次浏览

系统 SHALL 挂载 `${VELA_ARTIFACTS_DIR}` 中的截图、Console 摘要、测试报告与日志，按任务与轮次浏览；证据缺失时 MUST 显式显示空态。

#### Scenario: 无证据时显示空态

- **WHEN** 某轮任务没有产生任何证据文件
- **THEN** 画布显示空态而不是空白或错误

#### Scenario: 越界路径被拒

- **WHEN** 请求读取 `${VELA_ARTIFACTS_DIR}` 之外的路径
- **THEN** 请求被拒绝并给出可见原因

