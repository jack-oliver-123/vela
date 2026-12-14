# environment-doctor Specification

## Purpose
TBD - created by archiving change v0-1-1003-native-desktop. Update Purpose after archive.
## Requirements
### Requirement: 原生环境诊断

`vela-native.exe doctor` SHALL 检查 Windows 版本、Credential Manager 读写删、Job Object 能力与只读诊断项，并以退出码表达结果。

#### Scenario: 诊断通过

- **WHEN** 在已安装 Windows 11 的机器上运行 `doctor`
- **THEN** 输出 Windows 版本、凭据读写删与 Job Object `kill-on-close` 结果，退出码为 0

#### Scenario: 未配置项返回非零

- **WHEN** ACP、MCP 或外部工具未配置
- **THEN** `doctor` 分项报告并返回 1，不静默通过

### Requirement: WSL 诊断

`vela-native.exe doctor` SHALL 检查 WSL 连通性、发行版、核心版本、Linux 依赖与权限，并分项报告。

#### Scenario: WSL 未安装

- **WHEN** 机器未安装 WSL2 或目标发行版缺失
- **THEN** `doctor` 分项报告缺失项并返回非零退出码

