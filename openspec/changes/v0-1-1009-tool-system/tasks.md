## 状态口径（先读）

实现分布在三个基于 `main`（`2da8d83`）的并行分支，**均未合并**；本清单的勾选表示「已合入 `main` 且验证完成」，因此实现项在合并前一律保持未勾选，只在条目后标注承接分支。验证分三档，互不替代：

- **自动化通过**：单测 / CI 绿。三个实现分支的自动化结果**未在本 docs 分支核验**，合并时以各分支实际结果为准回填。
- **本机实测通过**：Linux 开发机实跑。仅文档断链检查在本分支实际运行（结果见第 7 节）。
- **未验证**：Windows 真机验收（真机桌面、真实模型 turn、Worktree 全链路）整体未验证，是收口开放项。

## 1. 工具注册表统一入口（`feature/1009-registry`，未合并）

- [ ] 1.1 静态注册表落地：11 个工具的声明（name、description、inputSchema、`risk`、`scope`）与分发处理同条目注册，`tools()` / `tools_for()` 与 `Turn::tool` 均从注册表派生，无第二处硬编码清单或分发分支
- [ ] 1.2 重名注册响亮失败；未注册工具名不出现在模型清单、调用返回未知工具错误且无副作用
- [ ] 1.3 `mcp_call` 经同一注册入口条件出现（受信任且启用服务器非空），服务器枚举排序
- [ ] 1.4 单测：注册表枚举与模型清单名称集合一致、每条目字段齐全、每个已声明工具可分发

## 2. 工具分级标记 risk / scope（`feature/1009-registry`，未合并）

- [ ] 2.1 11 个工具按 spec 标记表逐一标注（`mcp_call` 为 `write` / `external`，`vela_create` 为 `write` / `vela`，其余见表）
- [ ] 2.2 标记只作描述：无任何代码路径据此拦截 / 放行 / 审批；`write_file` 既有审批与 `mcp_call` 既有授权校验行为不变（1010 边界）
- [ ] 2.3 标记不进入模型可见 Schema 与 `context_prefix`
- [ ] 2.4 单测：标记表逐项相等、Schema 序列化不含 `risk` / `scope`

## 3. Append-Only 稳定前缀（`feature/1009-registry`，未合并）

- [ ] 3.1 工具 Schema 按名确定性排序、嵌套枚举排序，注册顺序与 MCP 配置顺序不影响序列化
- [ ] 3.2 动态上下文仍只经 `append_dynamic` 追加在最新 `user` 消息尾部，不污染前缀与落库原文
- [ ] 3.3 单测：连续两次 `context_prefix` 逐字节相同（含乱序注册、乱序 MCP 服务器配置两组对照）

## 4. 内置命令注册表与四命令（`feature/1009-commands`，未合并）

- [ ] 4.1 命令注册表落地（名称、说明、处理同处注册），`/status` `/compact` `/mcp` 语义与匹配方式不变，未知斜杠命令落回普通输入
- [ ] 4.2 新增 `/skills` `/hooks` `/agents` `/memory`：分别报告已装载 Skill、已配置钩子（只列不执行）、已注册引擎 / Agent 及状态、双层记忆计数与位置（不倾倒全文）
- [ ] 4.3 无配置时四命令各自明确空态：一句说明、不报错、不空白、不虚构条目、不堆解释文字
- [ ] 4.4 单测：四命令空态与有配置列举、既有三命令回归、未知命令不被吞

## 5. 工具结果可观测（`feature/1009-observability`，未合并）

- [ ] 5.1 `tool.result` 补 `truncated` 布尔：超限为 `true`（`vela_diff` 256 KiB、`read_file` 字符上限、`glob` / `grep` 条目上限），未超与恰达上限为 `false`，与返回值内既有标记一致；不新增事件 kind
- [ ] 5.2 `durationMs` 分位数统计（计数、p50、p95、最大值，最近秩法确定性计算）从已落库 `tool.result` 现算并接入 `/status`；无样本时计数 0、分位明确为空
- [ ] 5.3 历史事件兼容：无 `truncated` 字段的旧 `tool.result` 读取与统计不报错、不回填
- [ ] 5.4 单测：`truncated` 三态（超限 / 未超 / 恰达）、分位数手算对照与重复查询稳定、无样本空态、旧事件容忍

## 6. vela_* 纳入与 vela_create 可观测（`feature/1009-registry` + `feature/1009-observability`，未合并）

- [ ] 6.1 6 个 `vela_*` 全部经注册表声明与分发，只读五件套口径与 1007 轨道 I 一致（路径默认隐藏、分页 `nextCursor`、Diff 截断、待审推导）
- [ ] 6.2 `vela_create` 不计入单 turn 有界调用上限、不限制建任务数量、不自动派发指令
- [ ] 6.3 每次 `vela_create` 成对 `tool.call` / `tool.result`（`callId` 对应）：成功含新建任务 ID / 仓库 / 引擎，失败（引擎未验证、槽位或端口耗尽）状态失败且原因明确，次数可由事件流计数
- [ ] 6.4 单测：同一 turn 多次创建超上限仍逐个执行、失败留痕且不建工作树

## 7. 文档与收口

- [x] 7.1 本 OpenSpec 四件套（proposal / specs/tool-system / design / tasks）写入 `feature/1009-openspec`，含 §3.6 复用检索记录
- [x] 7.2 `docs/roadmap/v0.1.1009.md` 与 `ROADMAP.md` 状态更新为「实现中（分支未合并）」，不宣称 DoD 达成
- [x] 7.3 文档断链检查 `cargo run --locked -p xtask -- check-docs-links` 已在本分支（Linux）运行通过：305 条相对链接、228 个 Markdown 文件，退出码 0
- [ ] 7.4 三个实现分支逐个合并（注册表先行，其余 rebase 后跑全量测试：fmt、clippy、vela-core 单测），合并后回填本清单勾选与各分支自动化结果
- [ ] 7.5 **Windows 真机验收（未验证，开放项）**：真机桌面执行四命令核对呈现与空态；真实模型 turn 调用 11 工具核对事件与折叠行；`vela_create` 真建 Worktree 全链路（含 Job Object 回收）；`vela_events` 分页与 `vela_diff` 256 KiB 截断真机可验。自动化与 Linux 本机结果不替代此项
- [ ] 7.6 归档本变更并回写能力基线（`openspec/specs/tool-system/`），同步 roadmap 状态为已交付口径
