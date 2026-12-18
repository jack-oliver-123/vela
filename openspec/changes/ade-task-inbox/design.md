## 复用检索

GitHub / 官方说明检索：`VS Code Agents Inbox sessions organize approval`、`Vibe Kanban task execution in review local workspaces`。

| 候选 | 核验快照 | 取舍 |
| --- | --- | --- |
| [VS Code OSS](https://github.com/microsoft/vscode/tree/e5a173e92971e1dcba5338057f77b8f3824e8886) / [官方 Inbox 说明](https://code.visualstudio.com/docs/agents/run/sessions/organize-sessions) | MIT 源码；2026-12-18 仍维护；Windows x64 有发行 | 可参考按需要处理事项分拣的行为；不引入 Electron、VS Code 的会话宿主或发行版。 |
| [Vibe Kanban](https://github.com/BloopAI/vibe-kanban/tree/09576b3e6589abe3ee11d090fc1abd506bc39272) | Apache-2.0；2026-12-05 有更新；产品提供 Windows 支持 | 可参考待审查任务的聚合入口，不能作为可独立嵌入组件；其任务、项目服务不是 Vela 的数据源。 |
| Vela 状态及 Radix Dialog | 跟随 Windows Tauri/WebView2 应用 | 直接复用 `vela_tasks`、`vela_events` 和现有对话框/审查标签，不引入运行依赖。 |

## 状态来源及边界

任务列表以当前连接的核心返回为准。不推测仅凭 `NEEDS_YOU` 代表等待审批；只有对应任务最新的归一化状态转移确认等待批准，且匹配的请求尚未决策，才显示待审批。只有当前 `NEEDS_YOU` 来自验收失败转移才显示验收失败。历史失败步骤、已批准请求和其他状态不会伪装成当前待办。无明确原因的活动仍显示为「需要处理」。

详情只在打开收件箱时查询；使用每任务事件游标，隔离环境和任务，最多并发三路。任务列表不可取显示不可用和重试，详情不可取保留任务且标记状态详细信息不可读。

点击条目只打开会话或现有验收/审查面板。不在收件箱内执行批准、拒绝、重跑验收、提交或发布。外部分支与 CI 状态不是本地受管任务状态，本变更不读取它们。

## 待审积压提示

沿用 [1007 的 WIP 软提示](../../../docs/roadmap/v0.1.1007.md)：只有当前环境任务列表已成功读出，并且实际处于 `READY_FOR_REVIEW` 的任务超过 3 个时，才在现有收件箱入口提示。待审批、验收失败、运行中和休眠不计入。任务暂不可读不显示历史数量或伪造「0」。收起侧栏后仍可从收件箱按钮及描述取得提示。没有新 IPC、通知、持久化或拦截条件，审批、创建、派发与后台运行按原流程。
