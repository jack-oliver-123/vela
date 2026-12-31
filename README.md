# Vela

面向个人全栈开发者的 Local-first 智能体开发环境（ADE），Windows 11 桌面端。

技术栈：Tauri 2（`apps/desktop`）+ React / TypeScript / Tailwind / shadcn 风格组件 / Motion（`apps/web`）+ Rust 核心（`crates/vela-core`）+ Windows Job Object 与终端 helper（`crates/vela-native`）。桌面运行只依赖 Windows 系统 WebView2，不需要 Node.js 运行时；Node/pnpm 仅用于构建前端。

## 本地开发

需要 Rust MSVC（CI 固定 `nightly-2026-12-23`，Ubuntu 检查用 `1.100.1`）、Node.js（见 `.nvmrc`）和 pnpm（版本与 `apps/web/package.json` 的 `packageManager` 一致）。

```powershell
pnpm --dir apps/web install --frozen-lockfile
pnpm --dir apps/web build
cargo build --locked -p vela-native -p vela-desktop
```

## 本地检查与测试

```powershell
pnpm --dir apps/web typecheck
pnpm --dir apps/web test
pnpm --dir apps/web build

cargo fmt --all -- --check
cargo clippy --release --locked --workspace --all-targets -- -D warnings
cargo build --release --locked -p vela-native
cargo build --release --locked -p vela-core --features test-fixture --bin vela-test-model
cargo test --release --locked -p vela-desktop -p vela-core -p vela-native -- --test-threads=1

cargo run --locked -p xtask -- check-versions
cargo run --locked -p xtask -- check-ipc-contract
cargo run --locked -p xtask -- check-workflow-pins
cargo run --locked -p xtask -- check-release-workflow
```

## 版本号与双轨发版

版本号使用标准三段式 SemVer，不再使用 `0.1.10xx` 四位数和 ROADMAP 预占版本号；仓库只从 `main` 发版，不维护长期 `dev` / `release` 分支。

| 渠道 | 版本 / Tag 格式 | GitHub Release | 程序名 | 默认数据目录 | identifier |
| --- | --- | --- | --- | --- | --- |
| 稳定版 Stable | `0.2.0` / `v0.2.0` | 正式版（`Latest`） | `Vela.exe` | `%USERPROFILE%\.vela` | `dev.vela.desktop` |
| 尝鲜版 Preview | `0.2.0-beta.1` / `v0.2.0-beta.1` | Pre-release（不抢 `Latest`） | `Vela-Preview.exe` | `%USERPROFILE%\.vela-preview` | `dev.vela.desktop.preview` |

两个渠道的单实例锁、数据库、`native.db`、命名管道 nonce、WebView2 本地数据目录、受管 worktree 目录以及可选 WSL 核心（`vela-wsl` / `vela-wsl-preview`，Linux 数据目录 `~/.vela` / `~/.vela-preview`）相互隔离，可以同时运行。外部客户端启动哪个包里的 `vela-mcp.exe`，默认就读写哪个渠道的数据目录（编译期渠道标记已内嵌在二进制中）；如需自定义路径，再用 `VELA_HOME` 显式覆盖。

### 一键发版（推荐）

在 GitHub Actions 页面选择 **Release** → **Run workflow**，`ref` 选 `main`（工作流会校验该 commit 已在 `origin/main` 上）：

1. `channel` 选 `beta`（尝鲜版）或 `stable`（稳定版）。
2. `base_version` 可选填 `x.y.z`；留空时取根 `Cargo.toml` 的 `[workspace.package] version`（当前基准 `0.2.0`）。
   - `beta` 自动递增该基准号的 `-beta.N`（如 `0.2.0-beta.1`、`0.2.0-beta.2`），也可在 `Cargo.toml` 里先把基准号升到 `0.3.0` 后再发 beta。
   - `stable` 发 `v<base_version>`；如果同名 tag 已存在会直接失败，要求先升基准号，绝不覆盖已有正式版。
3. 工作流自动跑完整 CI（复用 `.github/workflows/ci.yml`）、构建 `vela-test-model`、跑 release 测试、在 CI 编译时注入版本号和渠道配置（不改写 git 提交历史，也不污染 `Cargo.lock`）、在 Linux 侧校验 `vela-wsl --version`、在 Windows 侧打包 zip 并实际解压校验 sha256、`LICENSE` 与隔离 profile 烟测。
4. 只有全部通过后才由 `publish` job 在已验证 commit 上创建 tag 并发布 GitHub Release（自动生成 Release Notes，可用 `--notes` 中的渠道说明识别）。发版说明不需要预先在仓库里写 `docs/release/*.md`。

### 本地打包试跑

```powershell
# 默认打 <Cargo基准版本>-beta.1，可用 --label 指定任意合法的 x.y.z 或 x.y.z-beta.N
cargo run --locked -p xtask -- build-portable --label 0.2.0-beta.1
# 输出：
# release\vela-0.2.0-beta.1-win-x64\Vela-Preview.exe
# release\vela-0.2.0-beta.1-win-x64.zip（内含 LICENSE、SHA256SUMS.txt 与 README.txt）
```

`build-portable` 会先重新构建前端，构建完成后自动对产物目录和解压后的 zip 做校验。不带 `--win-only` 时还需要先在 WSL2 里构建对应版本的 Linux 核心并放到 `target/wsl/vela-wsl`（它内部嵌入了同一编译期版本号，必须与 `--label` 完全一致）；只打 Windows 部分可加 `--win-only`。

产物发布以 `release/<包名>.current.json` 指针为提交点：先把完整产物快照到 `release/.vela-generation-*` 并原子替换指针，再把平铺的目录、zip 与校验文件切换到同一代。指针发布失败时平铺产物不动；平铺切换失败时指针回滚到上一代。若进程在两步之间崩溃，指针已指向完整的新一代，下一次运行会在构建开始前先按指针把平铺产物自愈到同一代，即使这次构建随后失败，平铺产物也已完整。打包锁是操作系统文件锁（`release/.<包名>.packaging-lock/owner.lock`），进程崩溃或被杀后由系统自动释放，残留的锁目录不会阻断下一次运行，无需人工删除；同一包名已有构建在跑时，后启动的会直接报错退出。

## 提交纪律

- 想法直接开 GitHub Issues 跟踪，想到什么做什么，不预排版本号；改动走短分支 + PR 合入 `main`，CI 的 `checks` 和 `repo-checks` 为必需门禁。
- 最小改动、复用优先；未经用户信任的外部仓库默认冻结 `.vela.yaml` / `.vela/hooks/` 可执行段与第三方 `SKILL.md`。
