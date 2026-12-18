# Diff 文件导航

Conductor 的 [Diff viewer](https://www.conductor.build/docs/reference/diff-viewer) 支持从改动文件列表直接进入对应文件。Vela 原先将同一 diff 展开为连续列表，长 diff 的后段需要先展开再滚动。

复用检索：在 GitHub 检索 `Conductor diff viewer changed files` 和 `React git diff file navigation`；评估 Conductor 同类交互与开源 [react-diff-view](https://github.com/otakustay/react-diff-view)。前者不能作为本地组件复用；后者会替换已有 Diff 渲染，而且不负责 Vela 任务与历史预览的状态切换。现有渲染和 Git 边界已满足需求，因此不引入外部运行依赖。

从现有 Git diff 按文件头分组；可按路径筛选、查看单个文件或回到全量。未提交和提交预览复用同一逻辑。使用原生下拉框保留键盘操作，不新增侧栏，不改 Git 请求，也不改变工作区。
