# release-workflow Specification

## Purpose

发布工作流（`.github/workflows/release.yml`）的凭据边界：构建阶段执行依赖与构建脚本代码，发布阶段才需要仓库写权限，两者 MUST 分离。

## Requirements

### Requirement: 写权限只授予 publish job

发布工作流顶层权限 SHALL 为 `contents: read`；只有不运行构建工具与依赖代码的 `publish` job MAY 持有 `contents: write`。运行 `pnpm install`、Cargo 构建等第三方代码的 job MUST NOT 接收 GitHub token（环境变量或 secrets）。

#### Scenario: 构建 job 无写 token

- **WHEN** 发布工作流的构建 job 安装依赖或执行构建脚本
- **THEN** 该 job 的 token 只有读权限，且环境中不存在可写的 GitHub token

#### Scenario: publish job 发布构建产物

- **WHEN** 构建 job 完成并上传便携包 zip
- **THEN** `publish` job 下载该产物并以 `contents: write` 创建 GitHub Release，不运行任何构建工具

### Requirement: checkout 不持久化凭据

发布工作流的每个 `actions/checkout` 步骤 SHALL 设置 `persist-credentials: false`，使 token 不落入 `.git/config` 被后续构建脚本读取。

#### Scenario: 构建脚本读不到持久化凭据

- **WHEN** 构建 job 中被投毒的依赖或构建脚本读取 `.git/config`
- **THEN** 其中不存在持久化的 GitHub token

### Requirement: 权限边界由 CI 检查守护

仓库 SHALL 提供 `xtask check-release-workflow` 检查并在 CI 中运行，校验顶层只读、写权限仅在 `publish` job、非 publish job 无 token、所有 checkout 关闭凭据持久化；任一条件被破坏时 CI MUST 失败。

#### Scenario: 回归被 CI 拦下

- **WHEN** 有人把顶层权限改回 `contents: write` 或去掉某处 `persist-credentials: false`
- **THEN** CI 的 release workflow permissions 检查失败
