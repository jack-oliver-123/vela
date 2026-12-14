# herdr-core 接入评估

**结论：可以换掉终端层，不能换掉 ACP 层。**

`herdr-core`（`hc`）是成熟的终端守护进程，但它是**终端驱动**而非**协议驱动**：61,311 行 Rust 里没有任何 ACP 实现。它能把终端管得很好，不能替 Vela 管审批、任务状态与 Diff。

评估日期：本次迁移后。核验方式：浅克隆 `jack-oliver-123/herdr-core` 到临时目录读源码与 schema，未凭 README 推断。

## 一、复用检索记录（`AGENTS.md §3.6`）

| 项 | 值 |
| :--- | :--- |
| 候选 | [jack-oliver-123/herdr-core](https://github.com/jack-oliver-123/herdr-core)（fork，`master` = `2df14d7`） |
| 上游 | [herdrdev/herdr-core](https://github.com/herdrdev/herdr-core)（`v0.1.23` = `d214843`） |
| 许可 | Apache-2.0（干净）；内置 `ghostty-vt` 绑定 vendored libghostty |
| 语言 / 规模 | Rust 2024，61,311 行，265 个文件 |
| Windows | x86_64 支持，命名管道 + ConPTY |
| 可否固定 | 发行版二进制可按 SHA 固定；**crate 不可依赖**（`publish = false`） |
| 结论 | 部分采用：终端层可外包，协议层不可 |

## 二、事实清单

- **47 个 OpenRPC 方法**，schema 见上游 `schema/hc.openrpc.json`（55 个 schema 定义），版本 `0.1.23`。
- 方法面覆盖：`terminal.run/list/get/read/send/attach/wait/keys/kill/keep`、`events.subscribe`（推送流）、`machine.*` 与 `network.*`（跨机器，iroh relay）、`file.read/write/edit`、`doc.get/set`。
- 传输：本机 socket；Windows 下为**命名管道**，ACL 限本账户与 SYSTEM。
- **零 ACP**：`grep -ril "acp|agent-client-protocol|session/load|session/new"` → 0 命中。
- **无工具调用审批模型**：唯一的 approval 是 `network.*` 的浏览器登录授权，与写入审批无关。
- **agent 状态来自 OSC 7501**：`status.rs` 注释写明「Words are the program's own; nothing is translated」。`blocked` 时可带 `kind: permission|question|auth`，但只是文字提示，不可结构化应答。
- **不可作为 crate 依赖**：`publish = false`；依赖锁死（`=1.19.0`、`=1.5.0`）会与 Vela 冲突；引入需连带 iroh、rustls、aws-lc 与需 Zig 构建的 vendored libghostty。
- **自带 `SKILL.md`**：定义父子 agent 生命周期、`hc send` 注入格式 `<hc from="t7 review">…</hc>`、五态 `working / idle / done / blocked / error`。

## 三、分层判断

| 层 | 归属 | 判断依据 |
| :--- | :--- | :--- |
| PTY / 进程存活 / attach / 屏幕快照 | **可外包给 hc** | 成熟度高于自建 `vt100` + ConPTY；`terminal.keep`、跨机器、命名管道 ACL 均已具备 |
| ACP 协议、工具调用审批、任务状态机、Diff、Checkpoint、成本账本 | **必须留在 Vela** | hc 无此层；换掉会破 `AGENTS.md §3` 三条红线 |
| 跨机器编排 | **不采用** | 撞 `AGENTS.md §1`「V0.1 不做远程 Relay」 |

## 四、整体改用会破的红线

| 红线 | 后果 |
| :--- | :--- |
| 审批必须写入前拦截、`Ask`/`Deny` 透传规则名与原因 | 破：只能读屏幕文字再打字，无法枚举请求或前置拦截 |
| `operator_policies` 与 `session_grants` 物理分表 | 破：无审批对象可挂 |
| 前端只消费 `events.seq` 归一化事件 | 退化：事件变成「屏幕变化」，重放与断线补发语义丢失 |
| Diff / Checkpoint 以真实 Git 为真相源 | 仍可做，但丢失「哪次工具调用产生哪处改动」的映射 |
| 自研内核 KV-Cache 稳定前缀 | 不再适用：该内核被整体替换 |

另有两项 hc 不提供、但 v0.1.1004 已在处理的缺口：`session/load` 全量上下文恢复、按轮成本账本。**换 herdr 不会解决它们，只会更难**——终端里没有 `session/load` 概念。

## 五、终端的四条可测指标

是否外包终端层，由这四项实测决定，不靠主观判断：

1. **屏幕保真度**：同一段带颜色、进度条、宽字符与滚动的输出，`terminal.read` 与现有 `vt100` 解析结果逐行对比，差异行数必须为 0。
2. **attach 接管延迟与重连完整性**：记录 `terminal.attach` 接管耗时；断线重连后屏幕是否与断线前逐行一致。
3. **Job Object 职责是否重叠**：hc 自带进程回收，Vela 有 `vela-native.exe` 启动器。必须明确二选一，禁止双杀导致 `EBUSY`。
4. **孤儿进程**：`terminal.keep` 恢复后检查是否留下 Vela 无法回收的进程、端口或工作树。

四项里任一项不达标，终端层就不换。

## 六、版本落位

| 版本 | 内容 | 依赖 |
| :--- | :--- | :--- |
| [v0.1.1008](roadmap/v0.1.1008.md) | 语义对齐：父子 agent 生命周期、消息注入格式、五态映射 | 零依赖，不装 `hc` |
| [v0.1.1010](roadmap/v0.1.1010.md) 前置 | 终端层评估（上节四项指标）+ 只读接入（6 个方法） | 需要 `hc` 可用，且可降级 |

只读接入的六个方法：

```
hello -> server.status -> terminal.list -> terminal.get -> terminal.read -> events.subscribe
```

## 七、硬约束

1. **只读**：`terminal.send / keys / put / interrupt / kill` 与 `file.write / file.edit` 一律不调。这些能绕过 Vela 的审批层，属审批旁路。
2. **对着 schema 生成客户端**，不手搓管道协议。
3. **固定发行版二进制 SHA**，用 `hello` 的 `features` 做版本握手，不跟随 `hc update` 自动升级。
4. **必须可降级**：未安装 / 未运行 / `hello` 不兼容 → 全部禁用，主流程不受影响。
5. **永不替换 ACP 层**：无论终端层评估结果如何。

## 八、未决问题

- 终端层若确认外包，`hc` 成为可选常驻外进程，与 v0.1.1003 起「发布包不含常驻外进程」的卖点冲突，需要在发布说明里明确口径。
- 跨机器能力（`machine.*` / `network.*`）在 V0.1 明确不用，但 hc 默认可能已启用相关配置，接入时需确认不会被动联网。
