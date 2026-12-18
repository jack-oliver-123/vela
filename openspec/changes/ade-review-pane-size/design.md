# 会话与审查区的可调整宽度

桌面现有的单个审查区（审查、验收、终端）由固定宽度改为可调整。计算父容器的实际宽度，不推断侧栏状态。并排时至少给会话 280 px，给审查区 260 px；拖动热区 24 px，视觉分隔仍然一条淡线。容器窄于以上两区之和时，上下堆叠，不挤没会话；恢复空间时回到原选择。切换面板标签、窗口缩放、拖动不重新挂载会话与终端；关闭按钮仍依照原行为。偏好只保留在窗口当前工作区，不写存储、不修改任务。

分隔线遵照 [WAI-ARIA Window Splitter](https://www.w3.org/WAI/ARIA/apg/patterns/windowsplitter/) 的可聚焦分隔线和数值属性：左右键按分隔线实际移动方向，Home/End 到受控审查区的最小/最大。鼠标/触摸通过 Pointer Events 捕获当前拖动；没有可调整范围时不占键盘顺序。关闭仍用现有审查按钮，不加全局快捷键。

## 复用检索

GitHub 关键词：`react resizable panels window splitter keyboard pixel minima`。MIT 的 [react-resizable-panels](https://github.com/bvaughn/react-resizable-panels) 与 [react-resplit](https://github.com/KenanYusuf/react-resplit) 支持通用的分屏/键盘控件；前者需要用 Group/Panel 管理布局，后者核心单位为网格份额。这次必须在已有会话树保持同一审查/终端实例、在窗口变窄时切换自身 CSS 布局，而不是替换整个面板组；无需通用网格、弹窗或分屏持久化。直接复用现有 React、CSS Flex、ResizeObserver 和浏览器 Pointer Events，新增单个受控分隔线，不安装外部库或复制外部代码。

## 验收边界

生产前端无头用例验证分隔线可聚焦、键盘/拖动边界、840 px 的会话与审查区、低于下限的堆叠、缩放后恢复原宽与原开关。不代表原生 Windows WebView2、多显示器 DPI、真实屏幕阅读器或多窗户验收；不实现通用分屏、分屏编辑器或独立弹窗。
