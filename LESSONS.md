# LESSONS.md — Vela 活跃错题本（Self-Improvement Loop）

> **维护规则（严选大于堆积）**：
>
> 1. **硬上限 15 条**：当前共 `11 / 15` 条。超限时必须先合并、晋升或清理过时条目，严禁无限追加。
>
> 2. **固定 4 行格式**：每条仅保留 `问题`（含频次 `[xN]`）、`信号`、`规则`、`范围`。
>
> 3. **三级晋升机制**：同一错误累计到 **`[x3]`** 时，必须固化为确定性检查（优先 Lint / 单测 / `.vela/hooks/`，其次提炼一行合入 `AGENTS.md`），然后从本文件删除。
> 4. **归档机制**：每逢版本里程碑结项或条目连续 30 天零复发时，将有复盘价值的深坑冷归档至 `docs/lessons-archive.md`（不默认注入上下文），已失效的临时绕行直接删除。

## 活跃避坑条目

### L-01 Windows 清理 Worktree 前未终止子进程树 `[x1]`

* **信号**：删除或切换 Worktree 时抛出 `EBUSY`、`EPERM` 或 `resource busy or locked`，端口仍被占用。

* **规则**：`velad` 启动的所有 Worktree 子进程必须绑定 Windows Job Object；停止或删除前先终止整棵进程树并等待句柄释放，再执行 `git worktree remove`。

* **范围**：`Windows / velad / Worktree`

### L-02 策略引擎在 Windows 下静默拦截导致会话假死 `[x1]`

* **信号**：Agent 发起命令或写文件后前端长期停在 `WORKING`，既无审批卡片也无报错日志。

* **规则**：Policy Evaluator 每次返回 `Ask` 或 `Deny` 时，必须同步发出带规则名与原因的归一化事件并推至前端，绝不允许吞掉拒绝结果。

* **范围**：`velad / Policy Evaluator / ACP`

### L-03 动态时间戳塞入 System Prompt 打穿 KV-Cache `[x1]`

* **信号**：`/status` 中 `cached_input` 接近 0，多轮编码 Token 费用与首字延迟异常飙升。

* **规则**：禁止在 `System Prompt` 或工具 Schema 中注入当前时间、动态端口或变化中的任务态；所有动态上下文一律追加在最新 `user` 消息尾部。

* **范围**：`Vela Agent 内核 / Context Engineering`

### L-04 ACP `session/load` 恢复后丢失系统约束或附加目录 `[x1]`

* **信号**：重连或恢复外部 ACP Agent 会话后，模型忘记仓库 `AGENTS.md` 规范或无法访问跨目录文件。

* **规则**：调用 `session/load` 或 `session/resume` 时，与 `session/new` 一样强制显式重传完整 `systemPrompt`、`mcpServers` 与 `additionalDirectories`。

* **范围**：`velad / ACP Adapter`

### L-05 前端 AI 生成代码漂移出纸感极简风格 `[x1]`

* **信号**：页面出现紫色渐变、重阴影套娃卡片、非 `shadcn-vue` 第三方重型组件或双重侧边栏。

* **规则**：编写任何 UI 组件前必须先对照 `DESIGN.md` 的语义 CSS 变量与禁忌表；工具调用只能用无边框内联灰字折叠行，动效严控在 `120ms–180ms`。

* **范围**：`Web UI / shadcn-vue`

### L-06 打包成单文件后 CLI 入口被重复执行 `[x1]`

* **问题**：`esbuild` 输出 CJS 后 `import.meta.url` 为空，CLI 的「当前文件即入口」判断退化成恒真，`--serve` 被 `runCli` 再解析一次，守护进程与命令分发同时跑；同类问题还出现在 `new URL('../sql/…', import.meta.url)`。

* **信号**：一次 `vela start` 打印两遍「velad stopped」或「Unknown command: --serve」，后台出现多个 `--serve` 进程。

* **规则**：打包入口只保留一个参数分发点，不要在 CJS bundle 里复用依赖 `import.meta.url` 的入口判断；资源路径改用显式环境变量（`VELA_SCHEMA_PATH`、`VELA_MOCK_AGENT`）。新增构建期依赖锁到已有版本（`esbuild` 必须与 vite/tsx 的传递版本一致，否则 pnpm 因 peer 生成第二份 vite，`vue-tsc` 报「两种同名私有属性」）。

* **范围**：`打包 / esbuild / cli`

### L-07 桌面壳验收未覆盖定稿界面 `[x1]`

* **信号**：窗口、托盘和启动测试通过，但成品仍沿用旧工作区，未按用户指定的五张 UI 稿逐页核对。

* **规则**：桌面开发前先核对 [界面定稿](docs/design/mockups/README.md) 与渲染技术要求；分别验收欢迎页、对话、任务总览、Diff 和 Verify，不以窗口壳或构建通过替代界面验收。

* **范围**：`桌面端 / UI 设计与验收`

### L-08 用陈旧本地 tag 与文档状态推断发布事实 `[x1]`

* **问题**：本地仓库从未 `git fetch --tags`，`git tag` 缺少已发布的 `v0.1.1005-native-preview.1`，又把 `ROADMAP.md` 的状态列当作事实源，于是把「已发布」误判为「待发布授权」。

* **信号**：本地 tag 数量少于 `ROADMAP` / `docs/release/` 中记录的发布条目，或某版本存在 release 文档却查不到本地 tag。

* **规则**：发布状态只以远端为准，先 `git ls-remote --tags origin`（必要时 `git fetch --tags`）核对，再用 release 页面确认产物；文档状态列与本地引用一律视为可能滞后，冲突时以远端为准并顺手修正文档。

* **范围**：`发布 / Git 引用 / ROADMAP`

### L-09 用前缀式 sed 叠加替换批量改相对链接 `[x1]`

* **问题**：迁移目录后用 `sed` 把 `../../` 改成 `../../../../`，但 `](../../` 既是目标模式又是 `../../../` 的前缀，同一条链接被加两次层级；部分链接因目标文件已不存在而被「存在性守卫」跳过，反而留在旧形态。

* **信号**：批量重命名或移动目录后，断链检查报出层级错位（如 `../../../../../x.md`），或新旧两种形态同时存在。

* **规则**：跨目录批量改相对链接一律用脚本按「旧绝对路径 → 新绝对路径 → 重算相对路径」处理，禁止用前缀式 `sed` 叠加替换；改写前不得用目标文件是否存在作为跳过条件。改完必须跑一遍全仓断链检查再宣称完成。

* **范围**：`文档迁移 / 相对链接 / 批量脚本`

### L-10 把「排期请求」当成「写完整变更工件」的授权 `[x1]`

* **问题**：用户只要求把能力排进下一版，agent 直接新建 OpenSpec change 并写完 proposal/specs/design，还顺手定下工具清单、写入范围与仓库归属，等于未经确认替用户做了设计决策。

* **信号**：用户原话只有「排进下一版 / 尽快做」这类排期词，没有「写提案 / 建 change / 写 design」；agent 却已经在 `openspec/changes/` 下产出多份 artifact。

* **规则**：排期请求只改 `ROADMAP.md` 与 `docs/roadmap/`；新建 change 与写 proposal/specs/design/tasks 必须先得到明确点名（沿用 openspec-explore 的 capture 确认规则）。设计取舍只能先以问题形式提出，不能先写进 artifact；已经写出的内容不能视为既成事实。

* **范围**：`OpenSpec / 变更捕获 / 授权边界`

### L-11 界面说明文字堆砌、只有真机才看见 `[x1]`

* **问题**：新建任务弹层同时铺开引擎、MCP 的限定说明、状态、版本、技能提示与部署说明，用户真机打开第一句话就是「文字太冗杂」；自动化测试和编译都发现不了。

* **信号**：一个弹层里出现 3 行以上纯解释性文字，或按钮标签里塞了 `名称 · 状态 · 版本 · 用法` 四类信息；对照 `DESIGN.md` 的无边框内联折叠与极简口径明显超标。

* **规则**：界面文案只保留当前决策所需的信息——标题、已选项、异常标记；安全约束压成一行短提示，调用语法写进 SKILL.md 而不是按钮标签。新增说明文字前先问「删掉它用户会不会做错事」，不会就删。改完必须真机打开该页面逐屏核对，不能只靠编译通过。

* **范围**：`GPUI / 界面文案 / 定稿稿核对`
