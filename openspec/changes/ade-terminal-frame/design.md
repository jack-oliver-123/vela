## 复用与版本边界

- GitHub 检索关键词：`vt100-rust Screen cell fgcolor Rust terminal`。直接用已有 Windows 服务端依赖 [doy/vt100-rust 0.16.2](https://github.com/doy/vt100-rust/tree/eb66ffaf7d771c13303ef73b29f6f2a56fdacecf)（固定 SHA、[MIT](https://github.com/doy/vt100-rust/blob/eb66ffaf7d771c13303ef73b29f6f2a56fdacecf/LICENSE)，现有 Windows x64 ConPTY 解析器）。复用屏幕单元属性，不引入前端虚拟终端或第二层 VT 解析。Cargo.lock 保持不变；新增同版测试依赖允许 Linux 跑真实 parser 用例。
- `vela_terminal_frame` 使用现有桌面端平台/环境限制，端点只读、只查现有任务终端。原 `vela_terminal_snapshot` 及桥接协议未改。版本 1 是每次替换整个 viewport，不是增量、滚动缓冲或可重放数据。超过 20,000 单元返回空值，前端改用旧接口；旧壳明确找不到命令时，在本次挂载中固定使用旧接口。权限、进程和正常读取错误仍显示且不清掉最后一帧。
- 后端直接遍历 `Screen::cell`，保留内嵌空格和有样式的行尾空格，宽字符只发起始格。相邻同样式文本合并，设备控制序列和 OSC 不进入结构化帧。前端只接受有限索引或 RGB 字节，映射到固定 CSS 属性，用 React 文本节点渲染，不生成 HTML、URL 或可执行链接。
- 这仍是回读屏幕的任务终端，不新增光标模式、滚动历史或调整 PTY 大小；Linux parser 与无头浏览器验收不能代替 Windows 实测。
