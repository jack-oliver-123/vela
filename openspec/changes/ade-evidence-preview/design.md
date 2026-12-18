# 验收证据预览

Core 仅允许读取已登记证据，返回标准 Base64，最多 8 MiB。界面原先直接显示了编码串；现在严格解码。复用检索关键词：`MDN TextDecoder fatal`、`MDN supported image file types Chromium PNG JPEG GIF BMP WebP`。采用浏览器内置 TextDecoder 与 [图片格式](https://developer.mozilla.org/en-US/docs/Web/Media/Guides/Formats/Image_types)，不引入 Base64、Markdown 或 HTML 渲染依赖。

日志和报告仅以文本节点预览，不运行 HTML、SVG 或链接。UTF-8 文本只展示前 128 Ki UTF-16 代码单元，截断提示可见；坏编码和无法识别的二进制明确提示。只有已登记为图片、且文件签名匹配 PNG、JPEG、WebP、GIF、BMP 的内容才放入 img。图片内容无法解码时显示错误。继续使用同任务、轮次、步骤和文件的请求隔离，不改 CSP、不请求外部网络。
