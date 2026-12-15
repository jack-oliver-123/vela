## Why

v0.1.1005 把 `${VELA_ARTIFACTS_DIR}` 里的证据挂进了 Verify 面板，但只有「一排文件按钮 + 纯文本前 64 KiB」：Markdown、Spec 与测试报告读不成文，截图只能一次看一张，几十份证据就开始靠翻找。证据挂上了却读不了，验收结论仍然要把人逼回文件管理器。

同时 `docs/design/mockups/05-agents-verify-evidence.jpg` 早就画好了目标形态：顶部汇总条 + 分级验收步骤 + 证据产物计数 + 并排的截图卡片。当前实现离这张定稿稿差着一整轮工作。按 `LESSONS.md` L-07，桌面开发前必须按定稿稿逐页核对，不能等做完再对。

技术上没有硬骨头：`gpui-kit 0.13` 已带 GPUI 原生富文本与卡片列表组件，仓库里一处都没用上；汇总、耗时与产物计数都能从现有 `verify.result` 事件算出来。

## What Changes

- 新增验收汇总条：整体状态（通过 / 含跳过 / 失败 / 运行中）+ 总耗时 + 「重新运行」入口，复用现有 `Core::verify`。
- 新增分级验收步骤呈现：步骤名 + 副标题（状态、退出码、`hook` / `optional` 标注）+ 右对齐耗时，替换现在「状态 · 名称 · 退出码」的平铺文本。
- 新增证据产物概览：产物计数与按类型（图片 / 报告 / 日志 / 其他）的 chip，类型可由 `artifactPaths` 直接推导。
- 新增截图相册：卡片带文件名，1–2 列随宽度自适应，选中项以大图查看并支持键盘切换。
- 新增文档成文渲染：Markdown / Spec / 测试报告以标题、列表、表格、代码块、外链呈现，替换「文本截前 64 KiB」路径；超限与不支持语法显式降级为源码视图。
- 新增过滤与轮次切换：默认展开最新轮次，历史轮次收进无边框内联下拉；过滤输入在证据不足 8 项时不显示。
- 列表改为按需：只取元数据，内容在选中时才拉取；卡片区用固定高度滚动容器与按需解码，不做虚拟滚动（v0.1.1013）。
- 保持授权模型不变：可读范围仍严格来自 `verify.result` 的 `artifactPaths`。
- **不做**（已拆到后续版本）：Mermaid 与公式成图（v0.1.1011）、Design Mode 点选回传（v0.1.1012）、万级证据索引与传输换代（v0.1.1013）、无限画布与图编辑（v0.1.1010）。本版不引入 Node、WebView2 或 Chromium。

## Capabilities

### New Capabilities

- 无。本版不新增能力域，只扩展现有证据台（capability `evidence-canvas`）的能力边界。

### Modified Capabilities

- `evidence-canvas`: 从「挂载与按轮次浏览」扩展为「汇总条 + 分级步骤 + 产物概览 + 相册 + 成文渲染 + 过滤与虚拟化」，并补充汇总口径、按需拉取与未采集数据的显示规则。

## Impact

- 改动：`apps/native/src/ui.rs`（`verify_panel`、证据预览、相册与汇总条）、`crates/vela-core/src/evidence.rs`（新增元数据列表接口，取内容入口不变）。
- 依赖：复用 `gpui-kit 0.13` 已启用的 `gpui-component`（富文本、卡片列表）与 `markdown` crate；不新增运行时，不新增外部二进制。
- 数据：沿用 `${VELA_ARTIFACTS_DIR}`、`verify.result` 事件字段与现有 8 MiB / 256 项上限；本版不改 SQLite 结构、不改索引。
- 不改动：`packages/velad` 与 `apps/web`（历史 Web 基线已冻结）。

## 未覆盖 / 未核验

- **未覆盖**：定稿稿里的语义 chip「Console 报错: 0」「网络 404: 0」缺数据源——核心目前不采集 Playwright 的 console 与 404 摘要。本版 chip 只呈现可从 `artifactPaths` 推导的类型计数；语义摘要缺失时显示「未采集」，**不得显示伪造的 0**，采集能力留待后续版本。
- **未覆盖**：定稿稿副标题里的「18 / 18 passed」测试计数同样缺数据源（`verify.result` 只有 `status` / `exitCode` / `durationMs` / `logTail`）。本版副标题呈现状态与退出码，不从 `logTail` 里猜数字。
- **未覆盖**：Mermaid 与公式渲染、Design Mode 点选回传、万级证据索引与缩略图缓存、无限画布视口与图编辑、HTML 内嵌预览（继续交外部浏览器）。
- **未覆盖**：证据授权模型与传输方式在本版不变，`8 MiB` 单文件上限与 base64 整文件读取原样保留。
- **未核验（承接 v0.1.1004/1005 缺口，未实测即本版 DoD 不成立）**：Windows 11 100% / 125% / 150% / 200% DPI 实机检查与重启后原生恢复；GPUI 各界面（含本版证据台）全部接到 `crates/vela-core` 归一化事件、不保留旧 Web 层状态。
- **未核验**：按定稿稿 `05-agents-verify-evidence.jpg` 的逐页视觉核对。未逐页对照前不得宣称完成。
