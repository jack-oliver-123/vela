## Reuse check

检索：`zed-industries/zed external agents custom command args`、`ACP custom agents executable arguments array Windows`。Zed 的[自定义引擎文档](https://github.com/zed-industries/zed/blob/c7f714d9e4f417b0d8481d830a3c8fccfe8e4e25/docs/src/ai/external-agents.md)明确分离 `command` 和字符串 `args` 数组；2026-12-18 核对其仓库仍活跃，[安装文档](https://zed.dev/docs/installation)支持 Windows。Zed 含多许可证组件，本次仅参考公开界面契约，不集成代码或运行时。Vela 已有 Settings 输入组件和接受 `Vec<String>` 的 Tauri 命令，因此无需解析 shell 语法或添加依赖。

## Behavior

每个参数输入框对应一个 argv 元素；零行表示无参数，新增但留空表示一个空参数。参数顺序、双引号、反斜杠以及参数内的空格保留，禁止 NUL。已保存参数默认折叠，展开按数组边界显示。

添加配置只调用 `vela_add_engine`，用户在原列表项显式探测才调用 `vela_probe_engine`。探测失败不修改配置或重放添加请求。添加 RPC 报错时不推断是否已落盘：保留输入并阻止重复提交，直到用户刷新配置列表；同名、同命令且 argv 完全相同表示可以使用已有配置。匹配不会修改或覆盖该配置。
