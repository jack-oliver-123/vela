## ADDED Requirements

### Requirement: 原生环境诊断

`vela-native.exe doctor` SHALL 检查 Windows 版本、Credential Manager 读写删、Job Object 能力与只读诊断项，并以退出码表达结果。

#### Scenario: 诊断通过

- **WHEN** 在已安装 Windows 11 的机器上运行 `doctor`
- **THEN** 输出 Windows 版本、凭据读写删与 Job Object `kill-on-close` 结果，退出码为 0

#### Scenario: 未配置项返回非零

- **WHEN** ACP、MCP 或外部工具未配置
- **THEN** `doctor` 分项报告并返回 1，不静默通过
