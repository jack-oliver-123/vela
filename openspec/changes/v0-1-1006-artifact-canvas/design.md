## Context

现状（v0.1.1005 交付）：

- `crates/vela-core/src/evidence.rs`：`list()` 遍历证据目录，带 `256 项/步` 与单文件 `8 MiB` 硬上限；`evidence()` 的授权靠匹配 `verify.result` 的 `artifactPaths`，返回整文件 base64。
- `apps/native/src/ui.rs`：`verify_panel()` 把每个验收结果渲染成一张卡（状态 · 名称 · 退出码、`轮次 xxx · 步骤 n`、一排证据按钮、折叠日志），`preview_evidence()` 选中后按扩展名分派——图片进 `img()`、HTML 写临时文件丢给外部浏览器、其余当文本截前 64 KiB。
- `verify.result` 事件字段：`tier / stepName / status / durationMs / logTail / artifactPaths / runId / stepIndex / exitCode / hook / optional`。**没有**测试计数、Console 摘要或 404 统计。
- `gpui-kit 0.13` 已启用 `gpui-component`（含 `TextView::markdown` / `html`、围栏插件钩子、`virtual_list`、`table`）与 `markdown` crate，但仓库里 `markdown` 出现 0 次，全部能力未被使用。
- 定稿稿 `docs/design/mockups/05-agents-verify-evidence.jpg` 已定义目标形态：顶部汇总条 + 重新运行、分级验收步骤 + 右对齐耗时、证据产物计数 + chip、并排截图卡片带文件名。

约束：发布包不得引入 Node、WebView2 或 Chromium；界面只消费 `crates/vela-core` 归一化事件；界面风格遵守 `DESIGN.md`（暖纸白、单侧栏、无边框内联折叠）。

## Goals / Non-Goals

**Goals:**

- 按 05 定稿稿落地验收面板：汇总条、分级步骤、产物概览、截图卡片。
- 文档证据（Markdown / Spec / 报告）在证据台内成文可读，不再退化为截断纯文本。
- 证据可按轮次切换、可过滤、按需解码，一步 256 项不卡。
- 授权模型零改动：可读范围仍只来自 `artifactPaths`。

**Non-Goals:**

- 不采集 Console 报错数、网络 404 数与测试计数（无数据源，见 D9）。
- 不渲染 Mermaid 与公式（v0.1.1011）、不做 Design Mode 点选（v0.1.1012）、不做万级索引与缩略图缓存（v0.1.1013）、不做无限画布（v0.1.1010）。
- 不内嵌浏览器，不改 `${VELA_ARTIFACTS_DIR}` 与 8 MiB / 256 项上限，不改 SQLite 结构，不改 `.vela.yaml` 步骤 schema。

## Decisions

### D1 文档渲染复用 `gpui-component` 的 `TextView::markdown`，不自研渲染器

- 备选：自研 Markdown → GPUI 节点树（`pulldown-cmark` + 手写布局）；用外部浏览器看报告；内嵌 WebView。
- 选择理由：`TextView::markdown` 与 `html` 已在依赖树内且随 `gpui-kit =0.13.0` 锁定版本，零新增依赖；它自带 `markdown_block_parser` / `markdown_block_renderer` 插件钩子，正好是 v0.1.1011 接管 ```` ```mermaid ```` 围栏的落点；自研布局会与既有主题、字号、行高体系脱节。
- 代价：渲染行为受上游 0.13.0 约束，升级 `gpui-kit` 需整包评估（仓库已固定 `=0.13.0`）。

### D2 相册卡片 1–2 列自适应，不做缩略图缓存

- 卡片带文件名，宽度不足时退化为单列；选中后以大图查看，复用现有 `img()` + `Image::from_bytes` 路径。
- 缩略图磁盘缓存、索引与虚拟滚动属于 v0.1.1013；本版用固定高度滚动容器 + 按需解码，卡片布局保持定稿稿的 1–2 列。

### D3 列表只返回元数据，内容仍走 `evidence()` 单一入口

- 新增 `evidence.index`（列元数据：名称、类型、大小、轮次、步骤）与既有「按名取内容」两段；取内容仍必须过 `artifactPaths` 校验。
- 备选：一次性返回所有内容的摘要。否决：放大 base64 传输并破坏「按需」前提。
- 元数据接口不得列出 `artifactPaths` 之外的路径；列表阶段不读文件内容。

### D4 本版不渲染 Mermaid，只在围栏处留接口

- 调研表明渲染可行（见「复用检索」的 `mmdr`），但它自述视觉质量尚未对齐 mermaid-cli，属于独立技术决策，放在 v0.1.1011 做质量对照后再启用。
- 本版行为：`mermaid` 围栏显示源码并标注「未渲染」；通过 `markdown_block_renderer` 预留接管点，避免 1011 再改一遍文档渲染主链。

### D5 本版不做无限画布；1010 自建视口

- 调研结论：GPUI 侧没有可集成的成熟无限画布（见「复用检索」），现有三个候选都挂不上本仓库锁定的 GPUI 生态。
- 1006 的界面叫**证据台**，是文档与证据阅读区，不提供坐标变换、图元与图编辑；1010 自建视口，不复用此处结构。

### D6 HTML 证据继续交外部浏览器

- 维持现有行为：写临时文件 → `open_url` → 提示「仅限可信页面」。内嵌 HTML 渲染等同内嵌浏览器，违反运行链红线。

### D7 命名：叫「证据台」，不叫「画布」

- 「画布」在本仓库**只指** v0.1.1010 的无限画布（平移、缩放、自由摆放、连线）。1006 这块界面统一叫**证据台**（证据与文档阅读区）。
- 理由：两者交互模型完全不同（列表·过滤 vs 坐标·拖拽），共用一词已在规划期造成误读；改名成本仅限 roadmap 与发布说明的文字。
- 备选：保留「Artifacts 画布」加后缀「（阅读）」。否决：后缀在口语与 issue 标题里会被省略，歧义依旧。
- capability 名 `evidence-canvas` **保持不变**：改 spec 目录名要迁移归档与全部引用，收益不足；命名差异在 `proposal` 与本文中显式声明。

### D8 以 05 定稿稿为准，逐项对齐

| 定稿稿元素 | 本版落点 | 数据来源 |
| :--- | :--- | :--- |
| 顶部绿色汇总条「全部验收通过 · 耗时 18.6s」 | 汇总条 | `status` 聚合 + `durationMs` 求和 |
| 「重新运行」按钮 | 调既有 `Core::verify(task, tier)` | 核心既有入口 |
| 分级步骤 + 右对齐耗时 | 步骤行 | `stepName` / `status` / `exitCode` / `hook` / `optional` / `durationMs` |
| 「证据产物 (2)」+ chip | 产物概览 | `artifactPaths` 按扩展名分类 |
| 并排截图卡片 + 文件名 | 相册卡片 | `artifactPaths` + `evidence()` |
| chip「Console 报错: 0」「网络 404: 0」 | **不实现语义值** | 无数据源，见 D9 |
| 副标题「18 / 18 passed」 | **不实现计数** | 无数据源，见 D9 |

- 定稿稿是版式与信息层级依据，不是数据契约：画面上出现但核心没有的数值，按 D9 处理，不靠猜。

### D9 缺数据源时显示「未采集」，严禁伪造 0

- `verify.result` 不含 Console 摘要、404 统计与测试计数；从 `logTail` 正则猜数字会在不同测试框架下出错，且违反「错误必须响亮」。
- 规则：能从 `artifactPaths` 推导的（产物总数、类型计数、文件名、大小、耗时、退出码）一律真实呈现；不能推导的（Console 报错、404、`n / m passed`）显示「未采集」或直接不显示字段。
- 后续若要补语义 chip，需先在核心侧定义证据侧 summary 文件格式，属于独立版本决策。

### D10 汇总口径与重新运行走核心入口

- 汇总状态：任一 `failed` → 失败；否则有 `skipped` → 「全部通过（含 n 项跳过）」；否则 → 「全部验收通过」；运行中 → 「运行中」。`optional` 步骤失败不翻转整体结论，但必须在步骤行可见。
- 「重新运行」只调 `Core::verify`，由核心产生新 `runId` 与新事件；界面不执行命令、不重放旧日志。

### D11 过滤阈值与轮次默认

- 证据 ≥ 8 项时显示按文件名过滤，< 8 项隐藏（避免定稿稿版式被一个常年空输入框破坏）。
- 默认展开最近一轮；历史轮次用无边框内联下拉切换，不新增第二个侧栏或浮层。

## 复用检索

检索时间：v0.1.1006 规划期。关键词：

```
GitHub:  infinite canvas language:rust / canvas framework language:rust stars:>200
         node editor language:rust / whiteboard language:rust / diagram editor language:rust
         gpui language:rust stars:>30 / topic:gpui
crates:  infinite canvas / canvas / pan zoom viewport / node editor / graph editor / whiteboard
         mermaid / latex math typesetting / katex / svg render
```

| 候选 | 许可 | 最近提交 | 结论 |
| :--- | :--- | :--- | :--- |
| [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit)（`gpui-component`） | 见上游（已在依赖树） | 活跃 | **采用**：富文本、虚拟滚动、围栏插件钩子现成 |
| [pacifio/gpui-flow](https://github.com/pacifio/gpui-flow) | MIT | 2026-03 | **不采用**：节点图编辑器，`gpui` 依赖 zed `main` 的 git 版本且未发 crate，挂不上 `gpui-kit =0.13.0`；保留为 1010 的代码参考 |
| [tsingliuwin/boundless](https://github.com/tsingliuwin/boundless) | AGPL-3.0 | 2026-12 | **不采用**：无限白板 App，生态同源但 AGPL 传染，且本仓库尚未声明 `LICENSE`，无兼容判断依据 |
| [Manuree/Duckx-Canvas](https://github.com/Manuree/Duckx-Canvas) | Apache-2.0 | 2026-12 | **不采用**：`publish = false` 且钉死 zed rev `344bcda`；其 `geom / pathops / render` 分层可作 1010 架构参考 |
| [radiant-labs/radiantkit](https://github.com/radiant-labs/radiantkit) | MIT | 2025-11（停更） | **不采用**：非 GPUI、半年无提交 |
| [michaelshimeles/sketch](https://github.com/michaelshimeles/sketch) / [DeepanshuMishraa/sheet](https://github.com/DeepanshuMishraa/sheet) | Apache-2.0 / MIT | 2026-10 / 2026-12 | **不采用**：egui / 独立 App 形态，框架不同 |
| [Kethku/Pando](https://github.com/Kethku/Pando) | 无许可 | 2026-04 | **不采用**：无许可证即不可用 |
| [1jehuang/mermaid-rs-renderer](https://github.com/1jehuang/mermaid-rs-renderer)（`mmdr`） | MIT | 2026-07 | **暂不采用（留 1011）**：纯 Rust、23 种图，但作者自述视觉质量未对齐 mermaid-cli，需质量对照 |
| [go-routine-id/flowmaid](https://github.com/go-routine-id/flowmaid) | GPL-3.0-or-later | 2026-11 | **不采用**：GPL 传染性与本仓库许可状态冲突 |
| mermaid-cli（npm） | MIT | — | **不采用**：需要 Node，只能作证据生产侧工具，不能进桌面渲染链 |
| [linebender/resvg](https://github.com/linebender/resvg) | Apache-2.0 OR MIT | 2026-12 | **留作 1011**：SVG → PNG 光栅化，喂现有 `img()` 管线 |
| [katex-rs](https://github.com/katex-rs/katex-rs) | MIT | 2026-12 | **留作 1011**：纯 Rust KaTeX 实现 |

结论：本版需要的能力（富文本、固定高度滚动容器、卡片列表）在既有依赖里已经齐全，**不自研任何渲染器**；Mermaid、公式、无限画布各有独立候选与技术风险，统一推到对应版本并各自重新检索（`AGENTS.md §3.6`）。

## Risks / Trade-offs

- [Markdown 排版与 `DESIGN.md` 暖纸白体系不一致] → 只通过主题变量定制字号、行高、边框，按定稿稿逐页对照后再宣称完成；禁止引入霓虹渐变或重阴影卡片。
- [大文档一次性布局导致滚动卡顿] → 保留 8 MiB 上限 + 滚动容器；超限显式提示外部查看；实测记录写入发布说明。
- [Markdown 内嵌远程图片/脚本突破「不访问网络」] → 渲染过程不解析远程资源，图片仅允许证据目录内路径，越界按拒绝处理。
- [元数据接口成为授权旁路] → 元数据只来自 `artifactPaths` 已登记的条目；新增入口复用同一校验函数并补单测。
- [为对齐定稿稿而伪造 `Console 报错: 0` 一类数值] → D9 明令禁止；缺数据源显示「未采集」，并在发布说明中如实写未覆盖。
- [汇总条口径与用户直觉不一致（跳过被算成通过）] → 汇总文案显式写「含 n 项跳过」，不复用「全部通过」字样；`optional` 失败单独可见。
- [「重新运行」绕过核心直接重跑命令] → D10 规定只调 `Core::verify`，界面不执行命令。
- [上游 `gpui-component 0.13.0` 渲染行为不稳] → 版本已固定，不随上游漂移；升级需单独版本评估与回归。
- [DPI 缩放导致截图与文字模糊/裁切] → 承接 v0.1.1004 的 100%–200% 实机检查作为本版 DoD 的一部分，未实测即未完成。
- [「画布」一词在本版与 1010 含义不同，易被误读为已支持无限画布] → 本版界面统一叫「证据台」，「画布」只留给 1010；roadmap 与发布说明同步措辞。

## Migration Plan

- 无数据迁移：沿用 `${VELA_ARTIFACTS_DIR}` 与现有事件字段，SQLite 结构不变。
- 回滚：证据台是纯界面增量，出问题时回退到旧的逐条按钮 + 文本预览路径即可，不影响核心侧数据。

## Open Questions

- `TextView::markdown` 的表格在 780px 内容宽下是否横向溢出，需要一次实测再决定是否限宽或允许横向滚动。
- 步骤副标题若要显示真实测试计数，需要在 `.vela.yaml` 步骤或证据侧定义 summary 字段；本版不做，留待有需求时单独评估。
- 汇总条是否需要在运行中显示进度（已完成 x/y 步），取决于 `verify.result` 的 `running` 状态是否足够；实现阶段按事件实测再定。
