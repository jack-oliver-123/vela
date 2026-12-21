## 1. 锁定现有裁决语义

- [x] 1.1 用 LSP 核对申请、裁决、Pending、事件、工具分发和桥接入口的引用；确认 1009 注册表与模型前缀基线，不修改 1009 工件。
- [x] 1.2 用 Core 测试锁定 Deny > Ask > Allow、无策略才查会话、默认 NATIVE_APPROVAL、事务重查和分表不变；新增用例名包含 `approval`。

## 2. 绑定来源与轮次

- [x] 2.1 在 `lib.rs` 下沉 `request_approval_inner`，为内核 Pending 保存 kernel_call 与 Instant，迁移两处 `Approval::request` 和 MCP 构造点；验证普通请求不附加字段，内核请求与自动裁决可关联。
- [x] 2.2 保留 GUI `decide`，抽私有 `decide_from` 与 DecisionSource，核验 task、turn、request、非 idle 和内核归属，提交后才移除 pending。测试人工、策略、授权、超时来源和规则原因。
- [x] 2.3 实现 `decide_builtin_chat` 精确解析，验证三句、首尾空白、否定、引用、伪造来源、非内核请求、重复、过期、错任务与错轮次不会误批或消费其他请求。
- [x] 2.4 经 `bridge.rs` 的 `operations!` 增加四个 `&str => String; borrow` 参数，注册 Tauri `vela_decide_builtin_chat` 和 Web API；验证 Local/WSL 四参数往返、原 GUI 接口不变。

## 3. 工具分发前裁决

- [x] 3.1 `Turn::tool` 统一写带 turnId、callId 的调用与结果，闭包包住校验、门禁和执行。测试未知组合拒绝、三种决定工具均未知、模型 Schema 和稳定前缀逐字节不变。
- [x] 3.2 实现共享 `Turn::approve`，先 try_recv 再限时等待，超时仅提交 deny；从已提交事件取拒绝原因。测试短时限、并发点击、断开与缺失记录，保证无锁等待且无重复裁决。
- [x] 3.3 在 `interrupt_with_kind` 撤销事务补齐停止先赢的失败结果与耗时，验证旧轮次不能复活，拒绝和停止无残留 pending、无重复结果并回到 READY_FOR_REVIEW。
- [x] 3.4 按矩阵接入工作树直读、五个 Vela 查询与跨任务门禁。验证本任务、其他任务、全局、路径开关、非法参数、分页、截断和待审推导，拒绝前不读取目标数据。
- [x] 3.5 把写入预检移到审批前，锁内复查轮次、目录和路径；验证写入拒绝不落盘、放行仅写一次，MCP 原链不双审。
- [x] 3.6 严格解析创建参数并生成三元组目标；拆出 `Turn::create`，移除直通分支，锁内复核。验证未探针、资源耗尽、默认值、分隔符、managed、无自动派发与 GUI 直通。
- [x] 3.7 用 `with_turn`、临时 Git 仓库、独立线程与有界等待比对任务、分支、Worktree：默认 Ask 前不新增，允许后只建一次；人工拒绝、超时、停止与过期答复均不创建。
- [x] 3.8 用 `set_policy("kernel:vela_create:%", "Deny", "禁止建任务")` 覆盖即时拒绝、已有授权后拒绝、待审中新增禁令再允许；断言实际规则 ID、原因、零副作用和策略内容不被响应改写。
- [x] 3.9 验证显式 Ask 不可会话允许、允许一次不落授权、仅同会话同目标复用，换仓库、引擎、标题、读取范围或会话重新裁决。
- [x] 3.10 迁移 `kernel/tests.rs` 的 managed_tasks、pages、approvals、successful_and_rejected、ten_vela_create 等用例，仅对需放行的目标设 Allow；按 callId 配对，停止用例直测 create 锁内复核。Windows 与 `tests/kernel_vela_create_limit.rs` 均断言十次独立裁决与十组完成事件。

## 4. 聊天答复与可见性

- [x] 4.1 `types.ts` 和 `transcript.ts` 仅投影请求的非空 turnId、callId；`approval.ts` 增加 `approvalTextChoice` 和创建目标展示解析。测试旧事件、非法数组与原值回退。
- [x] 4.2 `ChatView.tsx` 仅在手动编辑时绑定当前内置卡片，替换主操作并统一 Enter；保留停止、IME、Shift+Enter、GUI 按钮与快捷键，处理不可会话授权及绑定失效。
- [x] 4.3 `App.tsx` 核对 transcript、文本和 revision，专用 API 成功才 clearIfUnchanged；失败保留草稿并显示错误。验证拒绝重放可见规则和原因，不另插消息、不展示成功输出。
- [x] 4.4 扩展 `ade-browser.cjs` 覆盖三句、否定或引用、输入法、换卡换任务、程序附加、过期失败、拒绝重放与 GUI 快捷键；断言审批只调用对应入口一次，不发送、插话或排队。

## 5. 分环境验收

- [x] 5.1 Windows 11 x64 执行 `cargo +nightly build --release --locked -p vela-native`，再执行 `cargo +nightly test --release --locked -p vela-core --lib -- kernel::tests approval grant operator_deny builtin_chat bridge::tests --test-threads=1` 和 `cargo +nightly check --locked -p vela-desktop`。
- [x] 5.2 Linux/WSL 执行 `cargo +nightly test --release --locked -p vela-core --test kernel_vela_create_limit -- --test-threads=1`，单独记录结果。
- [x] 5.3 执行 `pnpm --dir apps/web test src/lib/approval.test.ts src/lib/transcript.test.ts src/lib/taskInbox.test.ts` 与 `pnpm --dir apps/web build`；配置 VELA_PLAYWRIGHT_MODULE，必要时设 VELA_CHROMIUM_EXECUTABLE，执行 `node apps/web/tests/ade-browser.cjs`。
- [x] 5.4 在 Windows CI 用已信任临时 Git 仓库、真实 Tauri WebView2 桌面与确定性模型 fixture，执行审批端到端验收：触发创建、跨任务读、写入和规则拒绝，核对卡片、文字批准、按钮拒绝、规则原因及无残留运行态，并上传截图与事件证据。不得用浏览器 IPC fixture 代替真实桌面；不要求真实模型或本地手动验收。
- [x] 5.5 归档前复核 1009 同步顺序，消除仅标记条款冲突；按实际证据更新验收状态，运行 `openspec validate v0-1-1010-tool-approval --strict`。
