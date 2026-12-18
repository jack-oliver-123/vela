## Reuse check

GitHub 检索词：`Orca workspace sidebar worktree jump palette`、`Vibe Kanban workspaces project workspace filter search`、`React command menu cmdk`。

| 候选 | 固定版本与兼容性 | 取舍 |
| --- | --- | --- |
| [Orca](https://github.com/stablyai/orca/tree/ca1bde73e2b4a921632b17abeb0014a76dd191cd) | MIT；核对时 2026-12-18 有更新；完整桌面产品面向 Windows x64 等平台 | 参考快速跳转可按仓库和名称缩小范围的思路。其工作区导航依赖产品自己的工作区及标签结构，不适合作为可独立引入的 Vela 侧栏组件。 |
| [Vibe Kanban](https://github.com/BloopAI/vibe-kanban/tree/09576b3e6589abe3ee11d090fc1abd506bc39272) | Apache-2.0；核对时 2026-12-05 有更新；提供自己的跨平台工作区客户端 | 参考项目/工作区范围的概念。接入其看板与服务会重复 Vela 已有任务和 Worktree 数据源，且原生窗口不是插件宿主。 |
| Vela 现有 `Input` 和浏览器原生 `select` | 随现有产品交付；不新增运行时，支持 Windows WebView2 | 直接复用已使用的输入和选择控件。无需再接入命令面板库、看板或额外后台服务。 |

没有复制外部代码，也没有引入新的生产依赖。

## Data and interaction

筛选只读 Tauri 已加载的 `Task` 与 `Repository`。查询进行 Unicode NFKC 规范化和大小写归一；每个空格分隔的词均须命中标题、仓库名或分支之一，多个词可分布在不同字段。按选中的仓库 ID 缩小范围，再保留核心提供的组内顺序。查不到仓库时沿用行内显示的仓库 ID 作为搜索回退值。

搜索框 Enter 打开列表首个匹配项，使用状态分组的视图顺序；中文输入法组合期间不能启动跳转。Escape 清除搜索文字，无结果时可清除全部条件。条目依旧是原生按钮，仓库控件是原生下拉，键盘和鼠标都可操作。筛选不发送新 IPC，也不更改项目选择或会话状态；点击或 Enter 才走现有任务选择通路。

## Validation boundary

Vitest 覆盖过滤、分组优先顺序、无结果及失效仓库的历史会话。浏览器无头验收以真实 React 入口加 Tauri IPC 测试替身为界；不将其当作 Windows WebView2 前台实机验收。

## 任务休眠与唤醒的显示

会话标题栏只对可用的当前任务快照发出休眠或唤醒。未完成的请求不可重复提交；前端不先改任务状态。错误只显示在发起操作的工作树与会话下，不能在切换后的会话里出现。操作返回后重新读取核心快照；若读失败，则保留已知状态，提示状态未确认并允许只重读、不重发。未改变核心工作树归属、信任检查、端口或槽位分配规则；应用仓库测试不代替 Windows 原生进程、终端和外部 Agent 启动验证。
