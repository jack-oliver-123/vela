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

### Requirement: 所有标签统一空 profile 烟雾

发布工作流对打包产物的烟雾 SHALL 对所有标签走同一条空 profile 断言（`xtask smoke-native-preview`：隔离 `VELA_HOME` 下运行 `vela-native.exe doctor`，断言空 profile 的预期失败行与退出码 1，且不初始化用户 profile），MUST NOT 按标签名分支，也 MUST NOT 在全新 runner 上裸跑 `vela-native.exe doctor` 并要求退出码 0——空 profile 下 ACP/MCP/登录检查必然失败，裸跑会使非 native-preview 标签（含正式版）在打包完成后必挂、无法发布。

#### Scenario: 正式版标签发布

- **WHEN** 推送不带 `native-preview` 的正式版标签触发发布工作流
- **THEN** 打包产物与 preview 标签走同一空 profile 烟雾断言，通过后继续上传与发布，不因空 profile 的预期检查失败而中断

### Requirement: 带后缀标签一律 prerelease

发布工作流 SHALL 只把与 Cargo 版本完全一致、无后缀的标签（如 `v0.1.1011`）作为正式版 Release 发布；任何带 `-<后缀>` 的标签（`rc`、大写 `PREVIEW`、`native-preview` 或其他任意后缀）MUST 以 `--prerelease` 发布。判定 MUST NOT 依赖后缀中是否含小写 `preview` 等特定子串。

#### Scenario: 候选版标签发布

- **WHEN** 推送 `v0.1.1011-rc.1` 或 `v0.1.1011-PREVIEW.1` 等带后缀标签触发发布工作流
- **THEN** 创建的 GitHub Release 带 prerelease 标记，不成为 Latest 正式版

#### Scenario: 正式版标签发布

- **WHEN** 推送与 Cargo 版本完全一致的无后缀标签触发发布工作流
- **THEN** 创建的 GitHub Release 不带 prerelease 标记

### Requirement: 权限边界由 CI 检查守护

仓库 SHALL 提供 `xtask check-release-workflow` 检查并在 CI 中运行，校验顶层只读、写权限仅在 `publish` job、非 publish job 无 token、所有 checkout 关闭凭据持久化、打包烟雾统一走空 profile 断言且不按标签分支、不裸跑 doctor、带后缀标签一律 `--prerelease` 且不按 `preview` 子串判定、linux-core job 实际执行 `vela-wsl --version`；任一条件被破坏时 CI MUST 失败。

#### Scenario: 回归被 CI 拦下

- **WHEN** 有人把顶层权限改回 `contents: write`、去掉某处 `persist-credentials: false`，或把烟雾改回按标签分支/裸跑 doctor，或把 prerelease 判定改回只认小写 `preview` 子串
- **THEN** CI 的 release workflow permissions 检查失败

### Requirement: 三处版本号一致

仓库 SHALL 提供 `xtask check-versions` 检查，校验根 `Cargo.toml` 的 `[workspace.package] version`、`apps/desktop/tauri.conf.json` 的 `version` 与 `apps/web/package.json` 的 `version` 三处完全一致；任一处缺失、非字符串或与其它处不一致时检查 MUST 失败并列出三处的值。CI 与 Release 工作流的 `preflight` job MUST 运行该检查，`xtask check-release-workflow` MUST 守护 release.yml 中存在该 preflight 步骤，使升版漏改任一处时在打包发布前被拦截。

#### Scenario: 升版漏改 Tauri 版本

- **WHEN** 只把 `Cargo.toml` 与 `apps/web/package.json` 升到新版本，`apps/desktop/tauri.conf.json` 仍是旧版本
- **THEN** CI 的版本一致性检查失败并列出三处版本号，Release preflight 同样失败、不进入打包

#### Scenario: 三处一致时正常发布

- **WHEN** 三处版本号完全一致
- **THEN** `xtask check-versions` 通过，Release preflight 继续校验标签与该版本匹配

### Requirement: linux-core job 实际执行 vela-wsl 烟雾

发布工作流的 `linux-core` job 构建 `vela-wsl` 后 SHALL 实际执行 `./target/release/vela-wsl --version` 并断言输出恰为 `vela-wsl <workspace 版本>`；Windows job 无法执行 Linux ELF，其 `test -f` 存在性检查 MUST NOT 作为 vela-wsl 的唯一烟雾。`xtask check-release-workflow` MUST 守护该执行步骤存在。

#### Scenario: vela-wsl 构建产物不可运行或版本不符

- **WHEN** linux-core 构建出的 `vela-wsl` 无法执行或 `--version` 输出与 workspace 版本不一致
- **THEN** 发布工作流在打包与发布之前失败

### Requirement: 文档断链检查覆盖代码段路径且锚点与 GitHub 一致

仓库 SHALL 提供 `xtask check-docs-links` 检查并在 CI 中运行。除相对链接外，检查 MUST 覆盖行内代码段与围栏块中形似仓库相对路径的引用（以已知顶层目录开头、带文件扩展名、无占位符/通配符/构建产物段），按仓库根与引用文件所在目录两种解析任一存在即通过，不存在时 MUST 失败并指出文件与行号；刻意懒创建的 `docs/adr/` 与文档中引用的外部项目路径 MUST 以显式白名单豁免。标题锚点 slugify MUST 与 GitHub 一致：保留字面下划线、仅去掉配对的下划线强调分隔符，重复标题按 github-slugger 语义编号并跳过已被字面标题占用的后缀，Setext 标题（`===`/`---` 下划线式）MUST 被识别，YAML front matter MUST NOT 被误判为标题。

#### Scenario: 代码段引用已删除文件被拦下

- **WHEN** 文档在行内代码段或围栏块中引用一个不存在的仓库相对路径文件
- **THEN** CI 的文档断链检查失败并指出该文件、行号与失效路径

#### Scenario: 占位符与懒创建目录不误报

- **WHEN** 文档代码段中出现 `docs/roadmap/v0.1.xxxx.md` 一类占位路径、构建产物路径，或指向尚未创建的 `docs/adr/` 的引用
- **THEN** 文档断链检查不因这些引用失败

#### Scenario: 含下划线与重复标题的锚点可达

- **WHEN** 链接指向含字面下划线的标题、重复标题的编号锚点或 Setext 标题
- **THEN** 检查按 GitHub 锚点规则判定其存在，不误报缺失锚点

### Requirement: 工具层测试在 CI 与 Release 运行

CI 与 Release 工作流的 `preflight` job SHALL 运行 xtask 单元测试（`cargo test -p xtask`）与 Codex ACP bundle 身份校验脚本的测试（`tools/test-verify-codex-acp-bundle.py`），MUST NOT 只编译不运行或仅靠文档手工运行；`xtask check-release-workflow` MUST 守护 release.yml 中存在这两个 preflight 步骤，使工具层与安全校验脚本的回归在合并与打包发布前被拦截。

#### Scenario: bundle 校验脚本回归

- **WHEN** `tools/verify-codex-acp-bundle.py` 的身份校验逻辑被改坏、其测试用例失败
- **THEN** CI 失败，Release preflight 同样失败、不进入打包

#### Scenario: xtask 检查回归

- **WHEN** xtask 的 release/docs/versions 检查逻辑被改坏、其单元测试失败
- **THEN** CI 失败，Release preflight 同样失败、不进入打包
