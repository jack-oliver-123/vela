## ADDED Requirements

### Requirement: WSL 诊断

`vela-native.exe doctor` SHALL 检查 WSL 连通性、发行版、核心版本、Linux 依赖与权限，并分项报告。

#### Scenario: WSL 未安装

- **WHEN** 机器未安装 WSL2 或目标发行版缺失
- **THEN** `doctor` 分项报告缺失项并返回非零退出码
