## 复用检索与决策

- GitHub 检索关键词：`t3 code new thread worktree project agent Codex ADE`。
- 候选：[T3 Code 线程文档](https://github.com/pingdotgg/t3code/blob/ce6a8464821060d461c14bfac570b4d8231ce07e/docs/user/thread-sidebar.md)（固定提交 `ce6a8464821060d461c14bfac570b4d8231ce07e`，[MIT](https://github.com/pingdotgg/t3code/blob/ce6a8464821060d461c14bfac570b4d8231ce07e/LICENSE)）。参考其先选项目、再区分共享检出与独立工作树的交互。上游桌面壳没有作为 Vela Windows x64/Tauri 组件的可直接嵌入接口；只参考行为，不复制代码或引入依赖。
- 复用现有 Vela Windows x64/Tauri 的仓库、信任、任务创建和首轮派发 API，不复制竞争产品实现，也不变更 Worktree 目录、权限或批准逻辑。

## 启动与切换

- 只接受当前所选项目的配置预览。默认使用受管工作树，不默认修改项目现有检出。
- 创建与派发结果分开处理。派发失败时显示已创建的会话，重试只针对同一会话 ID，不承诺首条消息未写入消息历史。
- 消息投影和游标与任务 ID 一起保存。缺少匹配快照时显示空投影并从 0 查起，弃用过时请求；聊天及审查组件随任务 ID 重建。
