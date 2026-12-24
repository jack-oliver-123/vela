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

发布工作流对打包产物的烟雾 SHALL 对所有标签走同一条空 profile 断言（`xtask smoke-native-preview`：隔离 `VELA_HOME` 下运行 `vela-native.exe doctor --isolated`，断言空 profile 的预期失败行与退出码 1，且不初始化用户 profile；WSL 与 Claude/Codex 登录行 MUST 为 `SKIPPED (isolated smoke)`，MUST NOT 接受宿主机真实 WSL 的 `OK` 或真实登录的 `logged_in` 作为烟雾结果），MUST NOT 按标签名分支，也 MUST NOT 在全新 runner 上裸跑 `vela-native.exe doctor` 并要求退出码 0——空 profile 下 ACP/MCP/登录检查必然失败，裸跑会使非 native-preview 标签（含正式版）在打包完成后必挂、无法发布。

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

仓库 SHALL 提供 `xtask check-release-workflow` 检查并在 CI 中运行，校验顶层只读、写权限仅在 `publish` job、非 publish job 无 token、所有 checkout 关闭凭据持久化、ci.yml 所有 checkout 关闭凭据持久化且其中每条 `npm install`/`npm ci` 命令带 `--ignore-scripts`、打包烟雾统一走空 profile 断言且不按标签分支、不裸跑 doctor、带后缀标签一律 `--prerelease` 且不按 `preview` 子串判定、linux-core job 实际执行 `vela-wsl --version`、同 ref 串行的顶层 concurrency、preflight 的 tag ref 与 release notes 前置校验、标签 commit 在 main 上且打包前复用 CI 全量门禁（ci-gates）、publish 幂等补传且不用 `--clobber`；任一条件被破坏时 CI MUST 失败。

#### Scenario: 回归被 CI 拦下

- **WHEN** 有人把顶层权限改回 `contents: write`、去掉 release.yml 或 ci.yml 某处 `persist-credentials: false`、去掉 ci.yml 某条 npm 命令的 `--ignore-scripts`，或把烟雾改回按标签分支/裸跑 doctor，或把 prerelease 判定改回只认小写 `preview` 子串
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

### Requirement: 手动触发只接受标签 ref 且快速失败

发布工作流的 `workflow_dispatch` 无版本输入，ref 本身即版本标签。`preflight` job SHALL 在 checkout 与工具链安装之前校验 `GITHUB_REF_TYPE` 为 `tag` 且 `GITHUB_REF_NAME` 以 `v` 开头；从分支（如 `main`）触发时 MUST 立即失败并提示在 Run workflow 时选择标签 ref，MUST NOT 等到版本匹配或构建阶段才失败。

#### Scenario: 从分支手动触发

- **WHEN** 在 GitHub 上以 `workflow_dispatch` 从 `main` 分支触发发布工作流
- **THEN** preflight 第一步即失败并说明须选择标签 ref，不进入 checkout、工具链与构建

#### Scenario: 从标签手动触发

- **WHEN** 以 `workflow_dispatch` 选择 `v` 开头的版本标签 ref 触发
- **THEN** preflight 继续校验版本号一致、release notes 与标签版本匹配

### Requirement: release notes 前置校验

`preflight` job SHALL 在 checkout 后、任何构建之前校验 publish 步将读取的 release notes 文件（`docs/release/` 下以标签命名的 Markdown 文件）存在且非空；缺失或为空时 MUST 立即失败并指出期望路径，MUST NOT 等 Windows 全量构建完成后才在 publish 步失败。preflight MUST NOT 为此持有 GitHub token；已有 Release 的检查由 publish 步的幂等逻辑兜底。

#### Scenario: notes 缺失

- **WHEN** 推送版本标签但仓库中没有对应的 release notes 文件或文件为空
- **THEN** preflight 在构建前失败并指出缺失路径，不进入打包

### Requirement: 同标签串行

发布工作流 SHALL 设置顶层 concurrency，按 ref 分组（同一标签同一组）且不取消进行中的运行，使同一标签的两次运行串行执行、MUST NOT 并发竞态创建或上传同一 Release；不同标签 MAY 并行。

#### Scenario: 同一标签重复触发

- **WHEN** 同一标签的发布运行尚未结束时再次触发同一标签
- **THEN** 第二次运行排队等待第一次结束，不与第一次并发发布

### Requirement: 发布幂等可重跑

`publish` job SHALL 先查询该标签是否已有 Release：不存在时按原方式创建（标题、notes、带后缀标签一律 prerelease）；已存在时 MUST 只补传缺失的 zip 与 sha256 资产，MUST NOT 覆盖已上传资产（不用 `--clobber`），资产齐全时直接跳过上传；同名资产存在但状态不是 `uploaded`（上传中途失败的残留）时 MUST NOT 把它算作已发布，须先删除该残留资产再补传。已有 Release 是 draft 时，补齐资产后 MUST 将其发布，MUST NOT 在未真正发布时报告成功。已有 Release 的 prerelease 标记与标签判定不一致时，带后缀标签 MUST 校正为 prerelease；精确版本标签被误标 prerelease 时因 `gh release edit` 无明确的取消标记 flag，SHALL 警告提示人工处理而非使发布失败。查询 Release 因鉴权、网络等非「不存在」原因失败时 MUST 直接失败，MUST NOT 误走创建路径。

#### Scenario: 资产上传中途失败后重跑

- **WHEN** 上一次发布已创建 Release 但 zip 或 sha256 上传中途失败，修复后重跑同一标签
- **THEN** publish 只补传缺失资产并完成发布，不因 Release 已存在而失败

#### Scenario: 完整发布后重跑

- **WHEN** 该标签的 Release 与两个资产都已完整存在时重跑
- **THEN** publish 跳过上传并成功结束，不覆盖已有资产

### Requirement: Release 门禁不弱于 CI 且标签指向 main

发布工作流 SHALL 在 `preflight` 校验标签 commit 是 `main` 的祖先（全量历史 checkout 后 `git merge-base --is-ancestor` 对 `origin/main`），不在 main 上的任意 commit 打标签 MUST 在构建前失败。打包 job 之前 SHALL 以可复用工作流方式运行完整 CI（`ci-gates` job 复用 `.github/workflows/ci.yml`，只持 `contents: read`），使 docs-links、ade-headless、前端 typecheck/test/build、Windows 验收等合并门禁在标签 commit 上全部通过后才开始打包；Release MUST NOT 只跑弱于 CI 的子集。CI 工作流 SHALL 声明 `workflow_call`，其 concurrency group MUST NOT 以 `github.workflow` 为键——被 Release 调用时该值是调用方名称，会与 Release 的同 ref 串行组冲突而自取消。仅手动触发 CI 时启用的 WSL/浏览器烟雾 MUST NOT 因 Release 的 `workflow_dispatch` 被连带启用。`xtask check-release-workflow` MUST 守护以上接线。

#### Scenario: 标签打在未合并 commit 上

- **WHEN** 对不在 `main` 上的 commit 打 `v<版本>` 标签触发发布
- **THEN** preflight 在构建前失败并说明须先合并到 main 再打标签，不进入打包与发布

#### Scenario: 标签 commit 未过完整 CI 门禁

- **WHEN** 标签在 main 上，但该 commit 的 docs-links、ade-headless 或前端测试失败
- **THEN** ci-gates 失败，linux-core/windows-portable/publish 均不运行，不发布未过门禁的代码

### Requirement: CI checkout 不持久化凭据且 npm 安装禁脚本钉版

CI 工作流（`.github/workflows/ci.yml`）同样运行依赖与构建代码，其每个 `actions/checkout` 步骤 SHALL 设置 `persist-credentials: false`，使 token 不落入 `.git/config` 被后续构建脚本读取；其中每条 `npm install` 与 `npm ci` 命令 SHALL 带 `--ignore-scripts`，MUST NOT 运行包的生命周期脚本。浏览器 MCP 烟雾的 `@playwright/mcp` SHALL 以仓库内 `tools/browser-mcp/package.json`（精确版本）与 `tools/browser-mcp/package-lock.json` 钉版并以 `npm ci` 安装，MUST NOT 裸 `npm install @playwright/mcp@<版本>` 让传递依赖随上游浮动。`xtask check-release-workflow` SHALL 守护 ci.yml 的 checkout 凭据与 npm 禁脚本两项，任一被破坏时 CI MUST 失败。

#### Scenario: CI 构建脚本读不到持久化凭据

- **WHEN** CI job 中被投毒的依赖或构建脚本读取 `.git/config`
- **THEN** 其中不存在持久化的 GitHub token

#### Scenario: 浏览器 MCP 传递依赖钉版

- **WHEN** 手动触发 CI 的浏览器 MCP 烟雾步安装 `@playwright/mcp`
- **THEN** `npm ci --ignore-scripts` 按 `tools/browser-mcp/package-lock.json` 安装钉版的直接与传递依赖，不运行生命周期脚本，版本不随上游浮动

#### Scenario: 回归被 CI 拦下

- **WHEN** 有人去掉 ci.yml 某处 checkout 的 `persist-credentials: false`，或去掉某条 npm 命令的 `--ignore-scripts`
- **THEN** CI 的 release workflow permissions 检查失败

### Requirement: 工具链与 Action 钉版且有巡检

CI 与 Release 工作流中的每个第三方 Action SHALL 钉到完整提交 SHA（本地 `./` 工作流引用除外），Rust 工具链 SHALL 钉到精确版本（stable 用 `x.y.z`、nightly 用 `nightly-YYYY-MM-DD`，并经 `RUSTUP_TOOLCHAIN` 传递给嵌套的 cargo 调用，MUST NOT 用裸 `cargo +nightly`/`+stable` 覆盖钉版），Node 与 pnpm SHALL 钉到精确 `x.y.z`（Node 经 `.nvmrc`、pnpm 与 `apps/web/package.json` 的 `packageManager` 一致），runner SHALL NOT 使用 `*-latest` 浮动标签，clippy SHALL 带 `--locked` 与出货依赖集一致。仓库 SHALL 提供 `.github/dependabot.yml` 巡检 `github-actions`、`cargo` 与 `npm`，使钉版以可审查的升级 PR 形式更新而非静默漂移；`xtask check-workflow-pins` SHALL 在 CI 中守护以上钉版，任一浮动引用回归时 CI MUST 失败。

#### Scenario: nightly 变更不无故变红

- **WHEN** 上游发布新的 nightly 或 Action 新版本，而仓库代码未变
- **THEN** CI 与 Release 仍使用钉版的工具链与 Action，结果不随上游浮动变化；升级只经 Dependabot PR 审查后合入

#### Scenario: 浮动引用回归被拦下

- **WHEN** 有人把 Action 改回 `@v4`、工具链改回 `nightly`、runner 改回 `windows-latest`，或去掉 clippy 的 `--locked`
- **THEN** CI 的 `check-workflow-pins` 检查失败并指出浮动引用所在文件与行
