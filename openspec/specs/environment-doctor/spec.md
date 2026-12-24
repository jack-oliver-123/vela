# environment-doctor Specification

## Purpose
原生环境诊断（vela-native.exe doctor）与 WSL 诊断的检查范围和退出码契约。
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

### Requirement: doctor 隔离模式

`vela-native.exe doctor --isolated` SHALL 跳过会读取宿主机真实状态的检查——WSL 发行版遍历与 Claude/Codex 登录探测——并将这些行报告为 `SKIPPED (isolated smoke)`，MUST NOT 探测真实发行版或个人登录（包括忽略 `VELA_HOME` 的 `%USERPROFILE%\.vela\acp\claude`），跳过项 MUST NOT 计为失败。无参数的 `doctor` SHALL 保持全部真实检查不变。

#### Scenario: 打包烟雾在有真实 WSL 与登录的机器上运行

- **WHEN** 以 `--isolated` 运行 doctor 且宿主机装有 WSL 发行版、Claude 已登录
- **THEN** WSL2、Claude login、Codex login 三行均为 `SKIPPED (isolated smoke)`，结果不随宿主机状态变化

### Requirement: 设置页体检走当前环境

设置页「运行环境体检」SHALL 在当前 endpoint 对应的 core 上执行：本地环境查 Windows 本地 home，WSL 环境经 bridge 在 WSL core 上查 WSL home，MUST NOT 固定查本地 home。报告 SHALL 标注环境（本地或 WSL 发行版名）、被查 home 与环境代次，界面 SHALL 在报告前展示该标识；环境切换后旧报告 MUST NOT 留在界面上冒充当前环境结论，体检期间切换产生的迟到报告 MUST 被丢弃。

#### Scenario: WSL 环境下体检

- **WHEN** 当前环境为 WSL 发行版且用户运行环境体检
- **THEN** 报告来自 WSL core 的 ACP/MCP 配置，标注该发行版名与 WSL home

#### Scenario: 本地环境下体检

- **WHEN** 当前环境为 Windows 本地且用户运行环境体检
- **THEN** 报告来自本地 core 的 ACP/MCP 配置，标注 Windows 本地与本地 home

#### Scenario: 体检后切换环境

- **WHEN** 体检报告已展示后用户切换到另一环境
- **THEN** 旧报告被清除，不与新环境混淆

#### Scenario: 体检期间环境切走又切回同名环境

- **WHEN** 体检进行期间环境由 A 切到 B 又切回 A（如 Ubuntu→本地→Ubuntu，或同发行版重连），环境名与体检起始时相同但环境代次已递增
- **THEN** 该体检的迟到报告按代次不符被丢弃，不展示为当前环境结论

#### Scenario: 报告展示后切走又切回同名环境

- **WHEN** 体检报告已展示后环境由 A 切到 B 又切回 A，环境名相同但环境代次已递增（包括快照轮询未采到中间态的情形）
- **THEN** 旧报告按代次不符被清除，不留在界面上冒充当前环境结论
