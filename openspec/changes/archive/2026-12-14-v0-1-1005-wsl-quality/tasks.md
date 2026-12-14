## 1. WSL 原生核心

- [x] 1.1 `crates/vela-core` 构建为 Linux 核心，在发行版原生目录管理仓库、Worktree、Job/进程组、SQLite 与事件
- [x] 1.2 Windows 客户端通过一次性授权 loopback 或命名管道连接，令牌只存内存
- [x] 1.3 拒绝 `/mnt/c`、UNC 与符号链接绕行作为运行根
- [x] 1.4 环境切换器显示 Windows / WSL 与发行版，切换后任务、端口与审批保持一致
- [x] 1.5 `doctor` 检查 WSL 连通性、发行版、核心版本、Linux 依赖与权限

## 2. 质量闭环

- [x] 2.1 验收失败摘要回喂 Agent，最多复验一次，保留两轮日志与退出码
- [x] 2.2 `when` 路径筛选与 `${VELA_ARTIFACTS_DIR}` 证据目录
- [x] 2.3 `.vela/hooks/PreTaskExec` 与 `PostTaskExec` 单行命令，纳入信任与审批
- [x] 2.4 原生证据画布按任务/轮次浏览，缺失显示空态，越界拒绝
- [ ] 2.5 Markdown/Mermaid/Spec 原生浏览与轻量 HTML 外部预览（当前仅文本，图表渲染未核验）

## 3. 交付

- [x] 3.1 任务外只读预审，不提供工具
- [x] 3.2 合并前临时集成区语义冲突检查，原任务树不变
- [x] 3.3 Push 与草稿 PR/MR 在审批后执行，失败保留本地分支与重试入口
- [ ] 3.4 真实远端 PR/MR 与凭据链验收（仅本地裸仓库验证失败重试）

## 4. 工作台

- [x] 4.1 个人/项目 Markdown 记忆与会话开关
- [x] 4.2 `Today` 汇总与日期边界
- [x] 4.3 Token 与已知费用账本，未知费用不与零混淆
- [x] 4.4 深浅色主题与 `Ctrl+Shift+T` / `Ctrl+Shift+D`

## 5. 验证与发布

- [x] 5.1 Windows Release 47 项通过，6 项默认跳过
- [x] 5.2 Ubuntu 24.04 WSL2 Release 6 项通过
- [x] 5.3 隔离快照完成 Windows/Linux 构建，工作区 95 项测试通过
- [x] 5.4 发布 `v0.1.1005-native-preview.1`
