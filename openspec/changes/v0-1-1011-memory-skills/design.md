## Context

`with_memory` 先后追加两份全文，ACP 恢复失败会把历史拼入当前文本。`/skills` 只枚举目录。1007 的 `skill sync` 能生成外部工具说明，默认六只读，只有 `--allow-write` 才启用 `prompt_send`。本版沿用该在途变更，保留已有保护。

## Goals / Non-Goals

用户可核对来源、内容授权范围、安装目标和候选写入。外部 Agent 只接收用户确认复制的文件。无向量库、脚本执行、自动分发、外部安装 API、跨 Agent 映射或蒸馏。

## 复用检索

GitHub 检索 `agent skills frontmatter language:rust` 与 `markdown memory bm25 language:rust`，按固定提交对照下列实现。

- [Almanac](https://github.com/cjohnhanson/almanac/blob/94e314f209f6050a45b194aa167cb5df6d7b2e7c/src/skill.rs)（MIT，2026-11-21）允许缺失名称和描述，索引扫描忽略目录错误，无法给出逐项冻结原因。
- [kb-core](https://github.com/ttdonovan/kb-mcp/blob/2c37d2dd1e56cb9a8df0c05abc35d03e153a7664/crates/kb-core/Cargo.toml)（MIT，2026-12-10）依赖 Tantivy 和 RON，工作区不发布。两个各 16 KiB 的文件可逐行匹配，引入独立索引还需处理外部编辑失效。两项目均未见 Windows x64 发行资产，未验证源码构建。
- [skills-ref](https://github.com/agentskills/agentskills/tree/83021e2be457a9b6679148719c1f6074f0ad975e/skills-ref)（Apache-2.0，2026-11-04）是 Python 示例，引入运行时与桌面约束冲突。仅对照[公开规范](https://agentskills.io/specification)。
- 沿用 `serde_yaml`、`sha2`、`tempfile`、`rusqlite`、`workspace::safe_path`，借鉴 [Harness 调研 §2.4](../../../docs/agent-harness-evaluation.md) 的渐进披露、快照和错误可见性。

## Decisions

1. 原文与临时上下文分离。ASCII 单词和汉字二字组按去重交集排序，同分取较早行。项目无命中才读个人，最多三行共 4096 字节。12 KiB 提醒，超过 16 KiB 跳过并提示。仅普通模型请求附加，压缩从前缀、历史和原文重建，避免用户输入分隔符造成截断。ACP 只用原文检索。
2. 技能只来自当前 Core 的 `skills/` 一级目录。全局启用与仓库三态覆盖独立于信任。仓库信任与有序文件清单 SHA-256 同时成立才允许使用。预览覆盖 `SKILL.md`、`scripts/`、`references/`、`assets/`，确认重算。启动只解析有界头部，元数据变化复核，激活和使用前完整校验。模板 `vela` 必须与当前输出逐字节相同且仅供外部安装。
3. 工具注册表增加 `skill_read` 与 `memory_suggest`，均受调用上限和策略约束。目录仅披露可隐式调用项，显式指令保留用户原文并独立于本地命令。只对活动技能启动轮次监测，撤信后释放锁再按任务与轮次中断。事件预览不含正文。反馈绑定激活序号，按仓库及内容版本统计。
4. 建议只存进程内，以任务和轮次定位。事件只记录待办状态。确认、手动保存、关闭开关串行化，过期基线拒绝写入。界面按环境、任务和层隔离草稿与请求。
5. [Codex](https://learn.chatgpt.com/docs/build-skills) 与 [Claude Code](https://code.claude.com/docs/en/skills) 各使用当前环境用户目录。Claude 拒绝保留名称 `synced` 和 `anthropic-skills`。支持文件先复制，最后无覆盖发布入口，失败只回收本次未变化的文件。安装记录不带绝对路径。

## 后续复用建议（不属于本版实现）

既有 ACP 客户端是 `acp.rs` 中的手写 JSON-RPC 实现，本版未替换。GitHub 已核验官方 Rust SDK [agentclientprotocol/rust-sdk](https://github.com/agentclientprotocol/rust-sdk)（`agent-client-protocol` 5.9.0，Apache-2.0，main 提交 `dd927ca4c544adf3f315ac7a48dfd4a9fd2b9ac2`，2026-12-14 活跃，MSRV 1.88，`process` feature 含 Windows 支持，264 stars），以及 `agent-client-protocol-rmcp` 与现有 rmcp 的集成。迁移可复用官方传输与类型并缓解协议漂移，但会触动既有 ACP 生命周期与批准映射，应另立变更。

## Risks / Trade-offs

- 同长度同时间修改可能躲过元数据检查，执行边界完整校验。已送达内容无法收回。模型主动复述仍可能成为历史。
- 文件系统和 SQLite 无共同事务，保存冲突保留建议，安装记录失败显式提示并允许同内容重试补记。
- 用户级副本对所有项目可用，撤信不删除。适配器隔离、版本与登录状态可能影响发现，必须分别实测，不向 `CODEX_HOME` 补写。
