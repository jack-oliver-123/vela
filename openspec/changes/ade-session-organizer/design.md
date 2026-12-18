## 复用与选型

- GitHub 检索关键词：`t3code thread sidebar group project pin favorite thread`。
- 竞品参考：[T3 Code 侧栏说明](https://github.com/pingdotgg/t3code/blob/ce6a8464821060d461c14bfac570b4d8231ce07e/docs/user/thread-sidebar.md)（[MIT](https://github.com/pingdotgg/t3code/blob/ce6a8464821060d461c14bfac570b4d8231ce07e/LICENSE)，固定 SHA `ce6a8464821060d461c14bfac570b4d8231ce07e`）。其置顶与项目组织可作交互参考，但其应用级实现不是 Vela Windows x64 Tauri 中可直接接入的组件，因此不复制代码或引入依赖。
- 复用 Vela 单侧栏、现有筛选结果、WebView2 localStorage 和已有语义组件。收藏键使用独立版本及环境、数据根和稳定任务 ID，不随标题或仓库名称变化；任务临时不在列表时不删收藏。
- 需要你任务永远留在相应状态组。其他可见收藏单列，不重复渲染；按项目视图只对余下任务分组。存储异常作短提示，不中断任务浏览。
