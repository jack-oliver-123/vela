## 1. Rust 核心

- [x] 1.1 `crates/vela-core` 实现 SQLite（WAL）与归一化事件
- [x] 1.2 仓库信任与 `.vela.yaml` 配置哈希校验
- [x] 1.3 受管 Worktree 创建、脏树拒删与清理
- [x] 1.4 检查点与路径越界保护
- [x] 1.5 核心测试 2/2 通过

## 2. 原生界面

- [x] 2.1 `apps/native` GPUI 窗口与 44px 顶栏
- [x] 2.2 首页、对话、Agents 总览、专注 Diff、Verify 五态界面
- [x] 2.3 中文输入与中文回复
- [x] 2.4 对话内审批卡：拒绝后目标文件不变
- [x] 2.5 真实 Git Diff 展示与独立复验

## 3. Windows 加固

- [x] 3.1 `vela-native.exe` Job Object 启动器与 `kill-on-close`
- [x] 3.2 清理前验证进程、端口与工作树均已释放
- [x] 3.3 Maven/Vite 20 轮隔离压测 `EBUSY=0`
- [x] 3.4 Credential Manager 写读删
- [x] 3.5 `vela-native.exe doctor` 原生诊断

## 4. 发布

- [x] 4.1 原生候选包 `v0.1.1003-native-preview.1`，约 11.1 MB
- [x] 4.2 `cargo +nightly fmt` / `clippy -D warnings` / release 构建通过
- [x] 4.3 依赖检查未发现 Node、WebView2、Chromium

## 5. 未完成

- [ ] 5.1 系统托盘、Windows Toast、全局热键与任务栏角标
- [ ] 5.2 外部 ACP 适配器审批覆盖自检（当前明确拒绝未知适配器）
- [ ] 5.3 100/125/150/200% DPI、托盘后台零丢失、10 路并发、10,000 行 Diff 与长时内存实测
