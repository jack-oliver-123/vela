## 参考与复用

- GitHub 检索关键词：`openai/codex plan mode collaboration_mode Plan license`。参考 [Codex Plan 模式](https://github.com/openai/codex/blob/0fc835be7b8dc3d381674ac11816ffc5c6010f17/codex-rs/collaboration-mode-templates/templates/plan.md)（固定 SHA `0fc835be7b8dc3d381674ac11816ffc5c6010f17`，[Apache-2.0](https://github.com/openai/codex/blob/0fc835be7b8dc3d381674ac11816ffc5c6010f17/LICENSE)）及 [OpenAI 对规划与执行分离的说明](https://developers.openai.com/blog/mastering-codex-remote-for-engineering)。它是 Agent 规划协议，不是可直接嵌入 Windows x64 Tauri 的本地编辑组件。本变更只借鉴先审后做，不复制上游源码、不启动模型。
- 复用已有 Radix Dialog、HomeView 启动回调和任务信任/Agent 准入。确定性计划格式化只输出用户已审阅的正文；不添加提示词，不改变底层权限和执行方式。
- 本地编辑态与已应用计划分开；取消不改现有待发送内容。已应用计划不可通过正文 Enter 直接发送；移除后恢复原普通草稿。任务创建失败保留已应用计划，已创建但首轮启动失败沿用原会话内重试。
