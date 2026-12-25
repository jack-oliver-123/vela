# AGENTS.md — Vela Engineering Contract

## 1. 项目定位与技术栈锁定

- 产品：Vela — 面向个人全栈开发者的 Local-first ADE（Windows 11 桌面端）。
- 核心架构：`apps/desktop`（Tauri 2 桌面壳）+ `apps/web`（React + TypeScript）+ `crates/vela-core`（进程内核心与归一化事件）+ `crates/vela-native`（Windows Job Object / 凭据 / 终端 helper）+ 外部 ACP Agents。
- 锁定技术栈：Rust Cargo workspace、Tauri 2、React + TypeScript + Tailwind CSS + shadcn/ui + Motion、SQLite（WAL）、Windows Job Object、ACP/MCP。Node/pnpm 仅用于构建前端，不是桌面运行依赖。
- 不做：移动端/远程 Relay、自研代码编辑器、自研多语言 LSP 引擎、向量数据库个人记忆（坚持 Markdown-first）。
- 开发与排期方式：想到什么做什么，需求与缺口直接记 GitHub Issues；**不使用 ROADMAP 预占版本号，不使用 OpenSpec**。需求真相源以代码与 `AGENTS.md` 红线为准，文档按需新建。

## 2. 常用命令（以仓库 `Cargo.toml` 为准）

- 格式检查：`cargo +nightly fmt --all -- --check`
- 静态检查：`cargo +nightly clippy --release --locked --workspace --all-targets -- -D warnings`
- 前端检查：`pnpm --dir apps/web typecheck && pnpm --dir apps/web test && pnpm --dir apps/web build`
- 单元测试：先 `cargo +nightly build --release --locked -p vela-native` 和 `cargo +nightly build --release --locked -p vela-core --features test-fixture --bin vela-test-model`，再 `cargo +nightly test --release --locked -p vela-desktop -p vela-core -p vela-native -- --test-threads=1`
- 仓库自检：`cargo run --locked -p xtask -- check-versions`、`check-ipc-contract`、`check-workflow-pins`、`check-release-workflow`、`check-verify-config`
- 本地打便携包：`cargo run --locked -p xtask -- build-portable --label 0.2.0-beta.1`

## 3. 版本与双轨发版规则

1. **版本号只用标准 SemVer 三段式**：稳定版 `x.y.z`（如 `0.2.0`），尝鲜版 `<下一版号>-beta.N`（如 `0.2.0-beta.1`）。禁止恢复 `0.1.10xx` 或 `native-preview` 命名。
2. **三处基准版本一致**：`Cargo.toml` `[workspace.package].version`、`apps/desktop/tauri.conf.json` `version`、`apps/web/package.json` `version` 始终一致（`xtask check-versions` 守护）。发版时的 beta 后缀、渠道 productName / identifier 通过编译期环境变量（`VELA_BUILD_VERSION`、`VELA_BUILD_CHANNEL`）与 `TAURI_CONFIG` 注入，不在 git 里堆 bump 提交，也不改 `Cargo.lock` 依赖解析。
3. **只从 `main` 发版**：不建长期 `dev` / `release` 分支。通过 GitHub Actions `Release` 工作流 `workflow_dispatch` 选择 `beta` 或 `stable` 渠道，`base_version` 可选。
4. **渠道隔离红线**：
   - 稳定版：`Vela.exe`、`dev.vela.desktop`、`%USERPROFILE%\.vela`。
   - 尝鲜版：`Vela-Preview.exe`、`dev.vela.desktop.preview`、`%USERPROFILE%\.vela-preview`。
   - 两个渠道的数据目录、单实例标识、worktree 根目录和 WSL 核心/数据目录必须保持隔离，不得交叉写库。
5. **Release 凭据边界**：`release.yml` 顶层 `contents: read`；只有不运行任何构建工具的 `publish` job 可以持 `contents: write`。尝鲜版一律 `--prerelease --latest=false`；稳定版不标 prerelease，且不覆盖已有同名 tag。

## 4. 不可逾越的工程红线

1. **Windows 专项底线**：
   - 所有子进程与 JSON-RPC stdio 强制 UTF-8，严禁依赖系统默认 GBK。
   - 受管 Worktree 必须落盘在数据目录下的短路径 `<数据目录>\wt\<short-id>`（默认 `%USERPROFILE%\.vela\wt\...`，尝鲜版为 `.vela-preview\wt\...`），并绑定进程树回收（Windows Job Object）防 `EBUSY`。
   - `sharedDirectories` 优先用 Directory Junction；严禁将编译产物目录（如 `target/`、`build/`）设为共享。
2. **协议与状态真相源**：
   - 界面与核心状态机只能消费 `crates/vela-core` 归一化后的内部事件流（`events.seq`），严禁在界面直接耦合 ACP v1/v2 原始报文。
   - Diff 与 Checkpoint 严格以真实 Git Worktree 为真相源，不强依赖 ACP Client 侧文件回调。
3. **安全与审批铁律**：
   - `operator_policies`（全局 L3 `Deny`）与 `session_grants`（会话临时放行）必须物理分表；审批响应绝不可修改全局策略。
   - Policy Evaluator 返回 `Ask` 或 `Deny` 时必须显式透传命中规则名与原因，严禁静默拦截导致会话假死。
   - 未经用户信任的外部仓库，默认冻结 `.vela.yaml` / `.vela/hooks/` 可执行命令与第三方 `SKILL.md`。
   - 第三方 CI 工具链与 Action 必须钉版（Action 钉完整提交 SHA，Rust 钉 `x.y.z` 或 `nightly-YYYY-MM-DD`），`checkout` 一律 `persist-credentials: false`，CI 中 `npm install`/`npm ci` 必须带 `--ignore-scripts`。
4. **自研内核缓存铁律**：
   - `System Prompt → 固定排序工具 Schema → 仓库 AGENTS.md` 必须保持 Append-Only 稳定前缀；动态时间与任务状态一律追加在最新 `user` 消息尾部。
5. **UI、交互与文案**：
   - 遵循 Apple HIG 的克制原则：单侧栏可收起、无边框内联工具折叠、使用 `apps/web` 的 shadcn/ui 风格组件与主题令牌（暖玻璃 × 纸感，见 `apps/web/src/index.css` 与 `appearance.ts`）。
   - 严禁炫技动效、紫色霓虹渐变、双重侧边栏、过度卡片化/容器套容器、无意义装饰小字或功能界面 Slogan。
   - 文案说人话、一句话只表达一个意思，不向用户解释内部架构与技术实现；中文输入法选词与键盘操作不得被外层卡片抢键。
6. **复用优先**：新增能力前先检索成熟开源实现；不引入需要常驻 Node/Electron 外进程的依赖来破坏红线。

## 5. 工作流与交付纪律

1. **最小改动半径**：优先修改已有文件与复用现有抽象，不顺手重构无关代码；删除废弃代码时一并清理因本次删除产生的无效导入与死引用。
2. **验证先于“完成”**：未运行对应的 `check` / `test` / `build` 前，禁止宣称完成；状态汇报只写“已通过”或“未通过 + 报错”。
3. **区分验收层级**：明确区分「自动化通过」「本机/真机实测通过」和「未验证」；不得把无头或 CI 通过说成实机交互验收通过，未验证项如实披露。
4. **错误必须响亮**：禁止吞掉异常返回空值掩盖故障；无法验证时直说未验证并给出验证步骤。
5. **工作区边界**：不要擅自删除用户本地分支、worktree 或未提交改动；远端批量删除必须先做可恢复的备份并经用户确认。
