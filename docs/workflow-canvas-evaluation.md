# 可视化工作流画布 复用检索记录

**结论：模型可借鉴，代码不可复用。**

本记录按 `AGENTS.md §3.6` 建立，用于 [v0.1.1018](roadmap/v0.1.1018.md)（可视化工作流图谱与自主循环）。检索日期：本次迁移后。

## 一、检索结论

| 候选 | 链接 | 许可 | 判断 |
| :--- | :--- | :--- | :--- |
| **openteams** | [openteams-lab/openteams](https://github.com/openteams-lab/openteams) | Apache-2.0 | **参考设计，不复用代码**。技术栈为 Tauri + React + React Flow，撞 v0.1.1003 起的红线 |
| **React Flow** | [xyflow/xyflow](https://github.com/xyflow/xyflow) | MIT | **不采用**。需要 DOM/WebView，Vela 无 WebView |
| **`@vue-flow/core`** | [vue-flow](https://github.com/bcakmakoglu/vue-flow) | MIT | **不采用**。同上，且原规划稿写的是这一项 |
| Rust 图库 / 布局库 | 待检索 | 待核验 | **未核验**。见第四节待办 |

原规划稿写「复用右侧抽屉 + `@vue-flow/core`」，那是 v0.1.1003 之前（Tauri + Vue）的技术口径，已失效。

## 二、openteams 的可借鉴机制

openteams 的工作流模式于 v0.4.4（2026.05.20）上线 beta，v1.0.9（2026.08.04）完成「prompt 安全、预算上限、reviewer 循环不变式、每 prompt 预算分配、节点跳过」。以下四项是 Vela [v0.1.1018](roadmap/v0.1.1018.md) 原先缺失的结构性机制：

| 机制 | 它解决的问题 | Vela 原缺口 |
| :--- | :--- | :--- |
| **每节点预算分配** | 单个节点烧光整图预算 | 只有图级硬预算 |
| **reviewer 循环不变式** | 循环自我空转、无人校验 | 只有 LoopGuard 事后阈值检测 |
| **节点跳过（skip）** | 长图里跳过某节点而不整体重跑 | 无 |
| **prompt 安全** | 节点间传递的产物污染下游 prompt | 无 |

这四项已补入 [v0.1.1018](roadmap/v0.1.1018.md) 的任务清单与验收方向。

## 三、不复用代码的具体原因

1. **技术栈可对照但不可直接复用**：openteams = Rust 后端 + Tauri + React + React Flow + SQLx，与 Vela 当前 Tauri 2 + React 主线同源；但 Vela 的状态真相源是 `crates/vela-core` 的 `events.seq`，不能直接照搬 openteams 的前端驱动状态。引入其画布代码前必须重新检索并核对审批、事件与 Git 真相源约束。
2. **真相源不可移植**：openteams 运行记录落 `.openteams/`，工作流状态由 Tauri 侧驱动；Vela 要求前端只消费 `events.seq` 归一化事件，Diff/Checkpoint 以真实 Git Worktree 为真相源。
3. **审批模型未知**：README 提到 v1.0.5 支持「ACP 审批和 agent 权限配置」，但未说明是否物理分表、是否透传命中规则名。Vela 的 `Ask`/`Deny` 透传与分表是红线，不能靠未核验的外部实现替代。

## 四、待办检索（尚未执行，禁止当成已核验）

写 `design.md` 前必须补齐并记录结果：

- 关键词：`rust dag workflow engine`、`rust graph layout layered sugiyama`、`rust json schema validation workflow`
- 需要核验的项：许可证、最近提交、Windows x64 支持、能否固定到具体提交 SHA、是否引入常驻外进程或运行时不兼容
- 已知不采用：任何依赖 WebView / DOM 渲染的画布库

## 五、正向结论

openteams 把 Kimi 从自定义协议转成 ACP，并接入 DeepSeek Harness 与 Antigravity 的 ACP 实现。**ACP 生态在扩大**，Vela 押 ACP 作为统一协议层这一判断得到外部印证；短板仍在自身适配器数量（仅 1 个真跑通），而非协议选择。
