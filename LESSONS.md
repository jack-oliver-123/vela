# LESSONS.md — Vela 活跃错题本（Self-Improvement Loop）

> **维护规则（严选大于堆积）**：
>
> 1. **硬上限 15 条**：当前共 `7 / 15` 条。超限时必须先合并、晋升或清理过时条目，严禁无限追加。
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
