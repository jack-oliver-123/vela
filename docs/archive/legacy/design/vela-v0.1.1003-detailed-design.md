# Vela v0.1.1003 详细设计

[PRD](../prd/vela-v0.1.1003-prd.md) · [实施计划](../plan/vela-v0.1.1003-implementation-plan.md) · [视觉规范](../../../../DESIGN.md)

## 原生版架构决策（取代下面的 Tauri 方案）

`apps/native` 使用 GPUI Kit（GPUI + GPUI Component），以 Windows 原生窗口渲染 [01–05](../../../design/mockups/README.md)。顶栏 44 逻辑像素，单侧栏，审批与状态使用暖奶油/语义色。对话居中、工具内联，专注态不保留第二导航栏。设计稿的示例项目、模型名和验收结果不是预置数据。

`crates/vela-core` 作为进程内 velad：SQLite WAL 复用 001 DDL，单实例写锁，任务状态与 `events.seq` 同事务提交。桌面直接调用类型化 Rust 接口，不再开放监听端口、交换浏览器令牌或解析 ACP 帧。Tokio 承载后台工作；UI 只消费规范化变更。隐藏窗口不销毁运行时；退出前处理任务，异常重启将遗留工作明确标为中断，禁止重放写入。

Git 永远以任务真实目录为准。隔离目录位于 Vela 用户目录的 `wt/<short-id>`；只有自己创建、分支匹配且干净的树才允许清理。子进程走同包 Rust Job helper。可执行 YAML 按内容哈希显式信任，变更后重新审批。审批仅写会话授权与审计，绝不修改 operator policies。未知外部适配器不能绕过已有覆盖检查。原生版使用独立数据库，验证迁移前不就地覆盖 preview.1。

旧 `apps/desktop`、`apps/web` 和 TypeScript 服务是兼容性对照，不属于原生包运行依赖。旧版技术栈约束与本次明确选择的方案 B 不同，`AGENTS.md` 保留供维护者审阅更新。

## preview.1 历史设计 · D1 进程拓扑与授权

`Vela.exe → 本目录 node.exe + app/src/vela.cjs → velad → app/web`。不另打 Vue 包。以现有 CLI 的用户目录、锁、独占获取与健康探针为准；检查版本、PID 和 loopback 端口。启动不走系统 PATH，不打开浏览器。窗口只允许导航至选定的 `http://127.0.0.1:<port>`；不开放 shell、文件系统或凭据 IPC。WebView2 与浏览器均通过原来的同源 bootstrap 获取内存授权；禁止把令牌放入窗口 URL、日志、页面初始化脚本或持久化存储。

状态：探测 → 复用或拉起 → 健康 → 创建窗口 → 监护。进程退出后重探测并在原端口恢复，连续失败停止重试并提示。维持原 WebSocket 重认证、按 seq 追赶和去重；daemon 崩溃不承诺恢复执行中的模型进程。退出桌面只撤销桌面资源，停止服务沿用 `vela stop`。

## D2/D3 · 原生与 Web 边界

- Vue 检测桌面宿主后才挂载顶栏按钮。复用 `h-11`、Button、Lucide 与语义色；可拖动区不覆盖交互控件。WebView2 以逻辑像素缩放；EXE、窗口、托盘复用已有 `favicon.ico` / PNG。
- 关闭请求阻止销毁、隐藏窗口；托盘恢复先取消最小化再聚焦。热键转发仅限命令注册表中的三项。系统级 Ctrl 热键与仅窗口内快捷键有冲突时优先保留前台操作；不注册裸 Enter/Esc，避免系统范围截获输入。
- 从工作区 `NEEDS_YOU` 集合更新任务栏覆盖图标，归零移除；Toast 只消费未同步回放的新增状态，后台且已开启通知才发。原生信号不携带路径、审批文本、命令或凭据，失败不能影响事件入库或审批。

## D4 · Windows 进程树

`packages/worktree-win` 负责选择随包 Rust helper，Windows 启动任务时先建立不可继承的 Job、启用 `KILL_ON_JOB_CLOSE`，让启动器自身入 Job 后再创建实际命令，消除先运行后绑定的逃逸窗口。每次启动独立 Job，子孙自动继承；helper 监视 daemon 句柄，父死亡、超时、主动终止或命令退出均关闭 Job。原样继承 UTF-8 stdio，ACP 不经 shell，只有已受信的验收命令走 Windows 命令解释器。Dev Server 是任务派生进程，不从未信任 YAML 新增自启动入口。

停止流程：拒绝并发变更 → 关闭 ACP/终止 Job → 等待退出与分配端口可重新绑定 → 释放槽位 → 仅对自有树执行原有 Git 安全清理。端口超时保留任务并返回冲突；进程句柄延迟释放有界重试，不绕过脏文件检查，不按 PID 名称批量杀进程。非 Windows 保留原路径。

## D5 · 凭据与诊断

使用 `windows-rs` 的 `CredWriteW/CredReadW/CredDeleteW`、通用凭据及本机持久级别，由 Windows 保护；固定 Vela 命名空间，读取后释放系统缓冲区。对外只提供受限原生接口，不把 daemon 锁或 Web 令牌迁入凭据。doctor 用唯一临时键写入、比对并删除，独立检查系统、WebView2、Job 和凭据，任一必需项失败返回非零。无 DDL、协议变更；回退时先退出桌面并停服务，保留数据目录，不混用不同版本 helper。
