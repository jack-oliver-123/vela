# ROADMAP.md — Vela 版本规划索引（`v0.1.xxxx`）

> 版本号采用 `MAJOR.MINOR.xxxx`（4 位无前导零递增）。各版本的范围与验收标准见下表。
>
> `v0.1.1001` 和 `v0.1.1002` 是 Web MVP 历史基线；从 `v0.1.1003` 起主线切换为 **全栈 Rust 原生桌面**。`v0.1.1004` 及之后不再以 Tauri、Vue、WebView2 或 Node 作为桌面运行依赖。按现行 [AGENTS.md §3](AGENTS.md)，Windows 受管 Worktree 必须绑定 Windows Job Object 回收进程树；原生候选包未完成正式发布验收前，不宣称满足正式发布门槛。

## 后续版本统一约束

- 桌面界面统一使用 `apps/native`（GPUI Kit），任务状态统一来自 `crates/vela-core` 的归一化事件。
- 1004 先收口 1003 遗留的系统托盘、Toast、全局热键、任务栏角标和外部 ACP 适配器，再扩展并行编排。
- Windows 子进程必须经过 `vela-native.exe` Job Object 启动器；清理前验证进程、端口和工作树均已释放。
- 每版都区分“自动化通过”“本机实测通过”和“未验证”，不以构建通过或 Mock 结果替代真实 ACP、性能与恢复验收。

| 版本 | 主题 | 状态 | 详细规划路径 |
| :--- | :--- | :--- | :--- |
| **`v0.1.1001`** | Windows Web MVP | `开发者预览已发布` | [v0.1.1001](docs/roadmap/v0.1.1001.md) |
| **`v0.1.1002`** | 完整 Web 闭环与可选 Herdr Core PoC | `本地实现与验收完成` | [v0.1.1002](docs/roadmap/v0.1.1002.md) |
| **`v0.1.1003`** | 全栈 Rust 原生桌面与 Windows 加固 | [原生预览版已发布](https://github.com/jack-oliver-123/vela/releases/tag/v0.1.1003-native-preview.1) | [v0.1.1003](docs/roadmap/v0.1.1003.md) |
| **`v0.1.1004`** | 原生多任务与 ACP 生态 | [原生预览版已发布](https://github.com/jack-oliver-123/vela/releases/tag/v0.1.1004-native-preview.1) | [v0.1.1004](docs/roadmap/v0.1.1004.md) |
| **`v0.1.1005`** | WSL 原生核心与质量闭环 | [本地预览候选，待真实 ACP、远端交付验收和发布授权](docs/release/v0.1.1005-native-preview.1.md) | [v0.1.1005](docs/roadmap/v0.1.1005.md) |
| **`v0.1.1006`** | 高阶智能协调与原生画布 | `远期规划，DoD 待定` | [v0.1.1006](docs/roadmap/v0.1.1006.md) |
