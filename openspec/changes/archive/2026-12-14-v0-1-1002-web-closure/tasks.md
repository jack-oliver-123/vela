## 1. 事件与恢复

- [x] 1.1 补齐九类归一化事件与五态任务状态机
- [x] 1.2 按 `after_seq` 每批 200 条补历史，再由 `sync.complete` 切实时
- [x] 1.3 刷新、断网、daemon 与 ACP 异常重启各 3 轮验证零丢失零重复
- [x] 1.4 孤儿 Worktree 与数据库记录对账

## 2. 策略与审计

- [x] 2.1 四级 Policy Evaluator 档位与规则矩阵
- [x] 2.2 审批三选项与超时恢复，保留反静默与分表约束
- [x] 2.3 行为审计记录与系统/ACP/Git/验收四类日志轮转
- [x] 2.4 站内未读角标与可选浏览器通知

## 3. ACP 恢复与适配器

- [x] 3.1 `session/load` 与 `session/resume` 显式重传 `systemPrompt`、`mcpServers`、`additionalDirectories`
- [x] 3.2 外部适配器写入审批覆盖自检，未通过时建任务前拒绝并显示原因
- [x] 3.3 用固定版本 Claude ACP 适配器复验写入审批（拒绝 / 允许一次 / 取消）

## 4. 工作区

- [x] 4.1 多仓注册、`Worktree` / `Local` 双模式、外部 Worktree 发现与纳管
- [x] 4.2 `.vela.yaml` 与 `.vela.local.yaml` 合并、可执行配置预览与哈希变更重确认
- [x] 4.3 `sharedDirectories` 优先 Junction、失败降级拷贝，拒绝编译产物目录
- [x] 4.4 端口槽位分配，10 并发任务 20 个互异端口

## 5. 审查与交付

- [x] 5.1 Diff 文件树与大文件按需加载
- [x] 5.2 行级批注暂存并打包为单条提示词回传
- [x] 5.3 按轮次隐藏 Git Checkpoint 回滚，保护暂存区
- [x] 5.4 `Verify` 支持 `fast` / `full` 与 `when` 路径过滤，回显流式日志与退出码
- [x] 5.5 `Shell` 面板限定为只读输出，`Open in IDE` 与复制路径

## 6. Web 收口与验证

- [x] 6.1 Web 发布入口与生产静态页托管
- [x] 6.2 长转录虚拟滚动、贴底与帧级消息合批
- [x] 6.3 WAL checkpoint 移到后台，写入最大 1.74ms、`SQLITE_BUSY=0`
- [x] 6.4 浏览器性能基准：`59.95fps`、P95 帧间距 `17ms`
- [ ] 6.5 可选 Herdr Core 只读观察 PoC（未开展，与门禁独立）
