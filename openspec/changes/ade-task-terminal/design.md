## 复用与平台

- GitHub 检索关键词：`xterm.js terminal onData PTY snapshot Windows browser MIT`。
- 候选：[xterm.js](https://github.com/xtermjs/xterm.js/tree/196f7bca6f8c60137c8ee7dbfdbb7859c5b2fe7b)（固定 SHA `196f7bca6f8c60137c8ee7dbfdbb7859c5b2fe7b)，[MIT](https://github.com/xtermjs/xterm.js/blob/196f7bca6f8c60137c8ee7dbfdbb7859c5b2fe7b/LICENSE)）。其浏览器端不要求 Node 运行时，适合 WebView2；但需要连续原始 VT 流或有序快照与差量来正确显示颜色、光标模式和回滚。现有 Windows ConPTY API 返回的是 vt100 解析后的纯文本屏幕，不是假定可重放的原始流。此变更不引入双重解析，继续复用 Core、Tauri IPC 和既有文本输入组件。
- 单次拉取结束才安排下一轮，返回值替换整个 viewport。读取失败保留上次成功快照且报错，不把网络/WSL 或管道错误推断为 shell 已经退出。
- 常规光标、回车、删除和常见 Ctrl 组合键转为正常模式的控制字节；输入 IPC 保序，IME 提交后才发送。保留选中文字复制和 Shift+Tab 退出焦点。多行粘贴不直接执行。
- 切任务、切面板取消轮询及尚未发送的输入，不主动停止 shell；关闭按钮走现有 IPC，仍由 Core 管理进程树。
- 本次不支持色彩、滚动历史、动态重设大小、应用光标模式或完整终端模拟。无头测试验证字节、IPC 和界面时序，不替代 Windows ConPTY、Job Object、PowerShell 或 WSL 真机/CI 验收。
