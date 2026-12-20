## 验收账本

- [x] Rust fixture：链和菱形图分层准确、层内顺序稳定，空/无效项、重复节点/边、自依赖、断边和环给出可读错误（`0b3c6c1`，4 项已通过）。
- [x] 生产前端 Chromium 模拟 Tauri 外壳、调用真实 Rust 规划器：编辑角色与依赖、并行分层、环报错、迟到结果隔离、草稿按环境保存与复制；没有创建任务、派发或审批的 IPC。
- [x] [受控 Windows 无头](https://github.com/jack-oliver-123/vela/actions/runs/50453381785)（ce38ad6）：现有 Core、系统 shell 和进程回收，在 3–5 个临时工作树验证真实端口、输出归属、停止/回收及轮转，不接外部账户。
- [x] [受控 Windows Mission Control](https://github.com/jack-oliver-123/vela/actions/runs/50562882575)（f233149）：前台可观察 3–5 个独立工作树、Worktree 与端口对应、审批不串、取消和清理行为；这是生产调度的前置。
- [x] 前置通过后另开[受管工作树验收调度](../managed-verification-scheduler/proposal.md)，覆盖资源上限、失败局部重试、重启不重放和审批边界。
