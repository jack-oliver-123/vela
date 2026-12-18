# 隔离 Windows 真实 ACP 验收入口

默认只有**准备检查**。须在隔离 Windows VM 或独立 runner 运行，不用日常 Windows 桌面、项目、Vela 数据目录或个人已登录会话。准备只检查操作系统、已安装工具的位置与显式选择的本地 `.exe` 文件元数据和 SHA-256。不会启动工具或适配器（包括 `--version`）、注册、登录、探针、创建 profile、发消息、联网或碰远端仓库。

```powershell
powershell.exe -NoProfile -NonInteractive -File .\tools\test-windows-live-acp.ps1 -ConfirmIsolatedRunner -AdapterPath C:\isolated-tools\adapter.exe
```

输出的 `adapterFileVersion` 是文件元数据，可能为空，不代表协议协商。准备结果即便工具齐备也始终是 `liveValidation: NOT RUN`。通过准备不等于获得运行授权。

## 仅在另行取得授权后运行

确认隔离 runner、具体适配器、已登录的独立测试账号与消费限额。适配器应来自核实渠道，并用既有 SHA-256 核对。准备和真人运行都不复用个人 Vela profile；在隔离 VM 预先配置测试账号，不把密钥放进参数或日志。准备没有验证账号或访问模型，脚本也不替测试账号设置或强制消费限额。脚本只使用预缓存 Cargo 依赖，不会主动下载安装工具。此入口只接受固定盘上的明确本地 `.exe`，不把脚本、快捷方式或 shell shim 当成已核对的适配器。

在这些条件明确同意后，才可 **主动同时**选择 `-RunLiveAcp -ConfirmTestAccountAndBudget`，并提供准备时独立记录的 `-AdapterSha256`。可用 `-AdapterArgsJson` 传适配器所需的非秘密字符串数组。实际使用的启动命令和参数须已在隔离环境核验；不使用跳过审批或沙箱的标志。**准入 probe 自身就会发送模型提示词**，之后夹具另发拒绝和批准各一轮；因此不能拿它替代准备。适配器/供应商内部行为不由此脚本限流。

真实用例使用新建临时 `VELA_HOME` 和 Git 仓库，构建并绑定当次 Windows helper，只运行特定的 ignored 测试。脚本期望四条记录均存在，否则失败：

1. 明确拒绝写入，临时文件未生成；
2. 明确批准一次，出现中文回复和真实 Git Diff；
3. 本地固定内容验收通过；
4. 提交仅落临时任务分支，主检出不变，测试工作树清理。

两轮等待分别有限时，本地内容验收限时 15 秒；退出时只清理本轮临时工作区。它不能消除外部适配器自身的文件、网络或消费行为；实际限制由隔离 VM 和测试账号提供。单条通过不代替托盘、WSL、WebView2 或外部 Agent 会话重启恢复验收。3–5 并行工作树另用现有[隔离 Windows 无头脚本](windows-worktree-orchestration.md)，不将两个证据混记。没有当前 SHA 对应的 Windows 真运行记录以前，不勾选通过。

## 官方 Codex ACP npm 包：仅校验离线包身份

[Codex ACP v2.16.1](https://github.com/agentclientprotocol/codex-acp/releases/tag/v2.16.1)
的 npm 入口是 `dist/index.js`，不是独立的 Windows EXE。现有真实验收入口
不接收这个 JS 包，不能把 `node.exe` 当成已验的 ACP 适配器。

在受控环境另行审查并制备一个专用目录，根目录包含固定版本的 `node.exe`、
`package-lock.json` 和完整 `node_modules`（含 Codex ACP 的平台依赖）。
在目录只读、无并发写入的条件下，用 Python 3.11+ 核对独立提供的预期 SHA-256：

```powershell
python -I -B tools/verify-codex-acp-bundle.py --bundle C:\isolated-tools\codex-acp --expected-sha256 <独立可信的 SHA-256>
```

校验摘要覆盖专用目录内所有普通文件的默认数据流（含 Node、入口、依赖、
锁文件）及目录名，拒绝符号链接、重解析点、硬链接和大小写歧义。
摘要格式是 `["vela-codex-acp-bundle-v1", {相对路径: 文件SHA256或目录null}]`，
按键排序、ASCII JSON、无空白。不得用待校验目录自己生成的摘要充当信任来源。
这只是比对已制备目录的字节身份，不证明来源、依赖安装完整性、Node 的运行时解析、
Windows 签名或替代数据流，也不是针对并发修改的隔离机制。
它不安装依赖、不启动 Node 或适配器、不发模型请求；结果始终是
`liveValidation: NOT RUN`。实际通路仍需隔离 Windows、测试账号及明确限额，
并另行锁住 Node 的加载环境。
